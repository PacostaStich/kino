use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_PAGE_URL: &str = "https://github.com/PacostaStich/kino/releases/latest";
const RELEASES_API_URL: &str = "https://api.github.com/repos/PacostaStich/kino/releases/latest";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub release_url: String,
    pub installer_url: Option<String>,
    pub installer_name: Option<String>,
    pub installer_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    Launching {
        version: String,
    },
    Error(String),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UpdatePoll {
    pub changed: bool,
    pub should_exit: bool,
}

enum WorkerEvent {
    CheckDone(Result<Option<ReleaseInfo>, String>),
    Progress { downloaded: u64, total: u64 },
    DownloadDone(Result<(String, PathBuf), String>),
}

pub struct UpdateManager {
    state: UpdateState,
    rx: Option<mpsc::Receiver<WorkerEvent>>,
    silent_check: bool,
}

impl UpdateManager {
    pub fn new() -> Self {
        Self {
            state: UpdateState::Idle,
            rx: None,
            silent_check: false,
        }
    }

    pub fn state(&self) -> &UpdateState {
        &self.state
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self.state,
            UpdateState::Checking | UpdateState::Downloading { .. }
        )
    }

    pub fn check_for_updates(&mut self, silent: bool) {
        if matches!(
            self.state,
            UpdateState::Checking
                | UpdateState::Downloading { .. }
                | UpdateState::Launching { .. }
        ) {
            return;
        }
        self.silent_check = silent;
        if !silent {
            self.state = UpdateState::Checking;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        std::thread::Builder::new()
            .name("kino-update-check".into())
            .spawn(move || {
                let res = fetch_latest_release();
                let _ = tx.send(WorkerEvent::CheckDone(res));
            })
            .ok();
    }

    pub fn start_download(&mut self) {
        let UpdateState::Available(info) = self.state.clone() else {
            return;
        };
        let (Some(url), Some(name)) = (info.installer_url, info.installer_name) else {
            self.state = UpdateState::Error("Installer not found in latest release.".into());
            return;
        };

        let version = info.version;
        let expected_size = info.installer_size;
        self.state = UpdateState::Downloading {
            version: version.clone(),
            downloaded: 0,
            total: expected_size,
        };
        self.silent_check = false;

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        std::thread::Builder::new()
            .name("kino-update-download".into())
            .spawn(move || {
                let res = download_installer(&url, &name, expected_size, |downloaded, total| {
                    let _ = tx.send(WorkerEvent::Progress { downloaded, total });
                })
                .map(|path| (version, path));
                let _ = tx.send(WorkerEvent::DownloadDone(res));
            })
            .ok();
    }

    pub fn poll(&mut self) -> UpdatePoll {
        let mut out = UpdatePoll::default();
        let Some(rx) = self.rx.as_ref() else {
            return out;
        };

        let mut finished = false;
        while let Ok(ev) = rx.try_recv() {
            out.changed = true;
            match ev {
                WorkerEvent::CheckDone(Ok(Some(info))) => {
                    self.state = UpdateState::Available(info);
                    finished = true;
                }
                WorkerEvent::CheckDone(Ok(None)) => {
                    self.state = if self.silent_check {
                        UpdateState::Idle
                    } else {
                        UpdateState::UpToDate
                    };
                    finished = true;
                }
                WorkerEvent::CheckDone(Err(err)) => {
                    self.state = if self.silent_check {
                        UpdateState::Idle
                    } else {
                        UpdateState::Error(err)
                    };
                    finished = true;
                }
                WorkerEvent::Progress { downloaded, total } => {
                    if let UpdateState::Downloading { version, .. } = &self.state {
                        self.state = UpdateState::Downloading {
                            version: version.clone(),
                            downloaded,
                            total,
                        };
                    }
                }
                WorkerEvent::DownloadDone(Ok((version, path))) => {
                    finished = true;
                    match launch_installer(&path) {
                        Ok(()) => {
                            self.state = UpdateState::Launching { version };
                            out.should_exit = cfg!(target_os = "windows");
                        }
                        Err(err) => {
                            self.state = UpdateState::Error(err);
                        }
                    }
                }
                WorkerEvent::DownloadDone(Err(err)) => {
                    self.state = UpdateState::Error(err);
                    finished = true;
                }
            }
        }

        if finished {
            self.rx = None;
        }
        out
    }
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn fetch_latest_release() -> Result<Option<ReleaseInfo>, String> {
    let body = http_get_bytes(RELEASES_API_URL, "Accept: application/vnd.github+json\r\n")?;
    let release: GithubRelease =
        serde_json::from_slice(&body).map_err(|e| format!("Invalid update response: {e}"))?;

    if release.draft || release.prerelease {
        return Ok(None);
    }

    if !is_newer_version(CURRENT_VERSION, &release.tag_name) {
        return Ok(None);
    }

    let version = normalize_version(&release.tag_name).to_owned();
    let installer = select_installer_asset(&release.assets);
    let (installer_url, installer_name, installer_size) = match installer {
        Some(asset) => (
            Some(asset.browser_download_url.clone()),
            sanitize_installer_name(&asset.name),
            asset.size,
        ),
        None => (None, None, 0),
    };

    let release_url = if release.html_url.starts_with("https://") {
        release.html_url
    } else {
        RELEASES_PAGE_URL.to_owned()
    };

    Ok(Some(ReleaseInfo {
        version,
        release_url,
        installer_url,
        installer_name,
        installer_size,
    }))
}

fn select_installer_asset(assets: &[GithubAsset]) -> Option<&GithubAsset> {
    select_installer_asset_for(assets, std::env::consts::OS, std::env::consts::ARCH)
}

fn select_installer_asset_for<'a>(
    assets: &'a [GithubAsset],
    target_os: &str,
    target_arch: &str,
) -> Option<&'a GithubAsset> {
    let is_valid = |a: &&GithubAsset| {
        a.browser_download_url.starts_with("https://")
            && sanitize_installer_name_for(&a.name, target_os).is_some()
    };
    match target_os {
        "windows" => assets
            .iter()
            .filter(is_valid)
            .find(|a| a.name.to_ascii_lowercase().ends_with("-setup.exe"))
            .or_else(|| {
                assets
                    .iter()
                    .filter(is_valid)
                    .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
            }),
        "macos" => {
            let arch_tokens: &[&str] = match target_arch {
                "aarch64" => &["arm64", "aarch64", "apple-silicon"],
                "x86_64" => &["x86_64", "x64", "intel"],
                _ => &[],
            };
            assets
                .iter()
                .filter(is_valid)
                .find(|a| {
                    let lower = a.name.to_ascii_lowercase();
                    arch_tokens.iter().any(|t| lower.contains(t))
                })
                .or_else(|| {
                    assets.iter().filter(is_valid).find(|a| {
                        let lower = a.name.to_ascii_lowercase();
                        lower.contains("universal")
                            || (!lower.contains("arm64")
                                && !lower.contains("aarch64")
                                && !lower.contains("x86_64")
                                && !lower.contains("x64")
                                && !lower.contains("intel"))
                    })
                })
        }
        _ => None,
    }
}

fn sanitize_installer_name(name: &str) -> Option<String> {
    sanitize_installer_name_for(name, std::env::consts::OS)
}

fn sanitize_installer_name_for(name: &str, target_os: &str) -> Option<String> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    let valid_ext = match target_os {
        "windows" => lower.ends_with(".exe"),
        "macos" => lower.ends_with(".dmg"),
        _ => false,
    };
    if !valid_ext {
        return None;
    }
    Some(name.to_owned())
}

fn download_installer(
    url: &str,
    file_name: &str,
    expected_size: u64,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    let safe_name = sanitize_installer_name(file_name)
        .ok_or_else(|| "Invalid installer filename.".to_owned())?;
    let update_dir = std::env::temp_dir().join("Kino-update");
    std::fs::create_dir_all(&update_dir)
        .map_err(|e| format!("Failed to prepare update folder: {e}"))?;

    let final_path = update_dir.join(&safe_name);
    let part_path = update_dir.join(format!("{safe_name}.part"));
    let _ = std::fs::remove_file(&part_path);

    let result = http_download_to_file(url, &part_path, expected_size, &mut on_progress);
    if let Err(err) = result {
        let _ = std::fs::remove_file(&part_path);
        return Err(err);
    }

    let _ = std::fs::remove_file(&final_path);
    std::fs::rename(&part_path, &final_path)
        .map_err(|e| format!("Failed to finalize installer: {e}"))?;
    Ok(final_path)
}

fn launch_installer(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new(path)
            .arg("/CLOSEAPPLICATIONS")
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to launch installer: {e}"))
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open disk image: {e}"))
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = path;
        Err("Open the GitHub release page to install updates on Linux.".into())
    }
}

pub fn normalize_version(v: &str) -> &str {
    v.trim().trim_start_matches(['v', 'V'])
}

fn parse_semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let core = normalize_version(v)
        .split(['-', '+'])
        .next()
        .unwrap_or_default();
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver_tuple(current), parse_semver_tuple(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

fn parse_https_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "Only HTTPS update URLs are allowed.".to_owned())?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err("Missing host in update URL.".into());
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => {
            let port = p
                .parse::<u16>()
                .map_err(|_| "Invalid port in update URL.".to_owned())?;
            (h, port)
        }
        None => (authority, 443),
    };
    if host.is_empty() {
        return Err("Missing host in update URL.".into());
    }
    Ok((host.to_owned(), port, path.to_owned()))
}

#[cfg(target_os = "windows")]
fn http_get_bytes(url: &str, extra_headers: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    winhttp::get_stream(url, extra_headers, 30_000, |chunk, _total| {
        if out.len().saturating_add(chunk.len()) > 2 * 1024 * 1024 {
            return Err("Update metadata response too large.".into());
        }
        out.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(out)
}

#[cfg(not(target_os = "windows"))]
fn http_get_bytes(url: &str, extra_headers: &str) -> Result<Vec<u8>, String> {
    let _ = parse_https_url(url)?;
    let mut cmd = std::process::Command::new("curl");
    cmd.args([
        "--proto",
        "=https",
        "--tlsv1.2",
        "-fsSL",
        "--max-time",
        "30",
        "-A",
    ])
    .arg(format!("Kino/{CURRENT_VERSION}"));

    for line in extra_headers.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            cmd.arg("-H").arg(trimmed);
        }
    }
    cmd.arg(url);

    let output = cmd
        .output()
        .map_err(|e| format!("Could not run curl to check for updates: {e}"))?;
    if !output.status.success() {
        return Err("Could not reach GitHub. Check your internet connection.".into());
    }
    if output.stdout.len() > 2 * 1024 * 1024 {
        return Err("Update metadata response too large.".into());
    }
    Ok(output.stdout)
}

#[cfg(target_os = "windows")]
fn http_download_to_file(
    url: &str,
    dest: &Path,
    expected_size: u64,
    on_progress: &mut impl FnMut(u64, u64),
) -> Result<(), String> {
    use std::io::Write;

    let mut file = std::fs::File::create(dest)
        .map_err(|e| format!("Failed to create installer file: {e}"))?;
    let mut total = expected_size;
    let mut downloaded: u64 = 0;
    let mut last_report = Instant::now();

    winhttp::get_stream(url, "", 60_000, |chunk, content_len| {
        if let Some(len) = content_len {
            if len > 0 {
                total = len;
            }
        }
        file.write_all(chunk)
            .map_err(|e| format!("Failed to write installer: {e}"))?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if last_report.elapsed() >= Duration::from_millis(50) {
            on_progress(downloaded, total);
            last_report = Instant::now();
        }
        Ok(())
    })?;

    file.flush()
        .map_err(|e| format!("Failed to flush installer file: {e}"))?;
    if downloaded == 0 {
        return Err("Downloaded installer is empty.".into());
    }
    on_progress(downloaded, total.max(downloaded));
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn http_download_to_file(
    url: &str,
    dest: &Path,
    expected_size: u64,
    on_progress: &mut impl FnMut(u64, u64),
) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::process::Stdio;

    let _ = parse_https_url(url)?;
    let mut child = std::process::Command::new("curl")
        .args([
            "--proto",
            "=https",
            "--tlsv1.2",
            "-fsSL",
            "--max-time",
            "600",
            "-A",
        ])
        .arg(format!("Kino/{CURRENT_VERSION}"))
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not run curl to download update: {e}"))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture download stream.".to_owned())?;
    let mut file = std::fs::File::create(dest)
        .map_err(|e| format!("Failed to create installer file: {e}"))?;

    let mut buf = vec![0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_report = Instant::now();

    loop {
        let n = stdout
            .read(&mut buf)
            .map_err(|e| format!("Connection interrupted while downloading update: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("Failed to write installer: {e}"))?;
        downloaded = downloaded.saturating_add(n as u64);
        if last_report.elapsed() >= Duration::from_millis(50) {
            on_progress(downloaded, expected_size);
            last_report = Instant::now();
        }
    }

    let status = child
        .wait()
        .map_err(|e| format!("Failed to wait for download: {e}"))?;
    if !status.success() {
        return Err("Download failed. Please try again or open the release page.".into());
    }

    file.flush()
        .map_err(|e| format!("Failed to flush installer file: {e}"))?;
    if downloaded == 0 {
        return Err("Downloaded installer is empty.".into());
    }
    on_progress(downloaded, expected_size.max(downloaded));
    Ok(())
}

#[cfg(target_os = "windows")]
mod winhttp {
    use super::{parse_https_url, CURRENT_VERSION};
    use core::ffi::c_void;

    type HInternet = *mut c_void;

    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(
            psz_agent_w: *const u16,
            dw_access_type: u32,
            psz_proxy_w: *const u16,
            psz_proxy_bypass_w: *const u16,
            dw_flags: u32,
        ) -> HInternet;
        fn WinHttpSetTimeouts(
            h_internet: HInternet,
            n_resolve_timeout: i32,
            n_connect_timeout: i32,
            n_send_timeout: i32,
            n_receive_timeout: i32,
        ) -> i32;
        fn WinHttpConnect(
            h_session: HInternet,
            pswz_server_name: *const u16,
            n_server_port: u16,
            dw_reserved: u32,
        ) -> HInternet;
        fn WinHttpOpenRequest(
            h_connect: HInternet,
            pwsz_verb: *const u16,
            pwsz_object_name: *const u16,
            pwsz_version: *const u16,
            pwsz_referrer: *const u16,
            ppwsz_accept_types: *const *const u16,
            dw_flags: u32,
        ) -> HInternet;
        fn WinHttpSendRequest(
            h_request: HInternet,
            lpsz_headers: *const u16,
            dw_headers_length: u32,
            lp_optional: *mut c_void,
            dw_optional_length: u32,
            dw_total_length: u32,
            dw_context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(h_request: HInternet, lp_reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            h_request: HInternet,
            dw_info_level: u32,
            pwsz_name: *const u16,
            lp_buffer: *mut c_void,
            lpdw_buffer_length: *mut u32,
            lpdw_index: *mut u32,
        ) -> i32;
        fn WinHttpReadData(
            h_request: HInternet,
            lp_buffer: *mut c_void,
            dw_number_of_bytes_to_read: u32,
            lpdw_number_of_bytes_read: *mut u32,
        ) -> i32;
        fn WinHttpCloseHandle(h_internet: HInternet) -> i32;
    }

    struct Handle(HInternet);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn get_stream(
        url: &str,
        extra_headers: &str,
        receive_timeout_ms: i32,
        mut on_chunk: impl FnMut(&[u8], Option<u64>) -> Result<(), String>,
    ) -> Result<(), String> {
        let (host, port, path) = parse_https_url(url)?;
        let user_agent = to_wide(&format!("Kino/{CURRENT_VERSION}"));
        let host_w = to_wide(&host);
        let verb_w = to_wide("GET");
        let path_w = to_wide(&path);
        let headers_w = if extra_headers.is_empty() {
            None
        } else {
            Some(to_wide(extra_headers))
        };

        unsafe {
            let mut raw_session = WinHttpOpen(
                user_agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                core::ptr::null(),
                core::ptr::null(),
                0,
            );
            if raw_session.is_null() {
                raw_session = WinHttpOpen(
                    user_agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    core::ptr::null(),
                    core::ptr::null(),
                    0,
                );
            }
            if raw_session.is_null() {
                return Err("Could not initialize network session.".into());
            }
            let session = Handle(raw_session);

            let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, receive_timeout_ms);

            let raw_connect = WinHttpConnect(session.0, host_w.as_ptr(), port, 0);
            if raw_connect.is_null() {
                return Err("Could not connect to update server.".into());
            }
            let connect = Handle(raw_connect);

            let raw_req = WinHttpOpenRequest(
                connect.0,
                verb_w.as_ptr(),
                path_w.as_ptr(),
                core::ptr::null(),
                core::ptr::null(),
                core::ptr::null(),
                WINHTTP_FLAG_SECURE,
            );
            if raw_req.is_null() {
                return Err("Could not create update request.".into());
            }
            let req = Handle(raw_req);

            let (hdr_ptr, hdr_len) = match &headers_w {
                Some(h) => (h.as_ptr(), (h.len().saturating_sub(1)) as u32),
                None => (core::ptr::null(), 0),
            };
            if WinHttpSendRequest(
                req.0,
                hdr_ptr,
                hdr_len,
                core::ptr::null_mut(),
                0,
                0,
                0,
            ) == 0
            {
                return Err("Could not reach GitHub. Check your internet connection.".into());
            }
            if WinHttpReceiveResponse(req.0, core::ptr::null_mut()) == 0 {
                return Err("No response from update server.".into());
            }

            let mut status_code: u32 = 0;
            let mut status_len = core::mem::size_of::<u32>() as u32;
            if WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                core::ptr::null(),
                (&mut status_code as *mut u32).cast::<c_void>(),
                &mut status_len,
                core::ptr::null_mut(),
            ) == 0
            {
                return Err("Failed to read HTTP status.".into());
            }
            if status_code != 200 {
                return Err(format!("Update server returned HTTP {status_code}."));
            }

            let mut cl_buf = [0u16; 32];
            let mut cl_bytes = (cl_buf.len() * 2) as u32;
            let content_len = if WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_CONTENT_LENGTH,
                core::ptr::null(),
                cl_buf.as_mut_ptr().cast::<c_void>(),
                &mut cl_bytes,
                core::ptr::null_mut(),
            ) != 0
            {
                let wchar_count = (cl_bytes as usize / 2).min(cl_buf.len());
                String::from_utf16_lossy(&cl_buf[..wchar_count])
                    .trim_matches('\0')
                    .trim()
                    .parse::<u64>()
                    .ok()
            } else {
                None
            };
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut bytes_read: u32 = 0;
                if WinHttpReadData(
                    req.0,
                    buf.as_mut_ptr().cast::<c_void>(),
                    buf.len() as u32,
                    &mut bytes_read,
                ) == 0
                {
                    return Err("Connection interrupted while downloading update.".into());
                }
                if bytes_read == 0 {
                    break;
                }
                on_chunk(&buf[..bytes_read as usize], content_len)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions() {
        assert!(is_newer_version("0.1.1", "v0.1.2"));
        assert!(is_newer_version("0.1.1", "v0.2.0"));
        assert!(is_newer_version("0.1.9", "v0.1.10"));
        assert!(is_newer_version("0.1.1", "1.0.0"));
        assert!(!is_newer_version("0.1.1", "v0.1.1"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("0.1.1", "not-a-version"));
    }

    #[test]
    fn parses_https_urls_and_rejects_http() {
        let (host, port, path) =
            parse_https_url("https://api.github.com/repos/PacostaStich/kino/releases/latest")
                .unwrap();
        assert_eq!(host, "api.github.com");
        assert_eq!(port, 443);
        assert_eq!(path, "/repos/PacostaStich/kino/releases/latest");

        let (host, port, path) = parse_https_url("https://example.com:8443/a?b=1").unwrap();
        assert_eq!(host, "example.com");
        assert_eq!(port, 8443);
        assert_eq!(path, "/a?b=1");

        assert!(parse_https_url("http://github.com/file.exe").is_err());
    }

    #[test]
    fn selects_platform_assets_and_rejects_unsafe_names() {
        let assets = vec![
            GithubAsset {
                name: "../evil-setup.exe".into(),
                browser_download_url: "https://github.com/x/evil-setup.exe".into(),
                size: 10,
            },
            GithubAsset {
                name: "Kino-0.2.0-setup.exe".into(),
                browser_download_url: "https://github.com/x/Kino-0.2.0-setup.exe".into(),
                size: 42_000_000,
            },
            GithubAsset {
                name: "Kino-0.2.0-macos-arm64.dmg".into(),
                browser_download_url: "https://github.com/x/Kino-0.2.0-macos-arm64.dmg".into(),
                size: 38_000_000,
            },
            GithubAsset {
                name: "Kino-0.2.0-macos-x86_64.dmg".into(),
                browser_download_url: "https://github.com/x/Kino-0.2.0-macos-x86_64.dmg".into(),
                size: 39_000_000,
            },
        ];

        let win = select_installer_asset_for(&assets, "windows", "x86_64").unwrap();
        assert_eq!(win.name, "Kino-0.2.0-setup.exe");

        let mac_arm = select_installer_asset_for(&assets, "macos", "aarch64").unwrap();
        assert_eq!(mac_arm.name, "Kino-0.2.0-macos-arm64.dmg");

        let mac_x64 = select_installer_asset_for(&assets, "macos", "x86_64").unwrap();
        assert_eq!(mac_x64.name, "Kino-0.2.0-macos-x86_64.dmg");

        assert!(select_installer_asset_for(&assets, "linux", "x86_64").is_none());
    }
}
