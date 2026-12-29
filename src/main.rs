#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod ffmpeg_ffi;
mod media_controls;
mod player;
mod playlist;
mod probe;
mod resume;
mod screenshot;
mod settings;
mod settings_ui;
mod subtitles;
mod thumbnails;
mod ui;
mod updater;
mod video;
mod video_renderer;

use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;

pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/kino-icon.png");

#[cfg(target_os = "windows")]
mod win32 {
    use core::ffi::c_void;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWCP_ROUND: u32 = 2;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;
    const IMAGE_ICON: u32 = 1;
    const LR_SHARED: u32 = 0x8000;
    const GCLP_HICON: i32 = -14;
    const GCLP_HICONSM: i32 = -34;
    const SM_CXICON: i32 = 11;
    const SM_CXSMICON: i32 = 49;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> isize;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDpiAwarenessContext(value: isize) -> i32;
        fn GetDpiForWindow(hwnd: isize) -> u32;
        fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
        fn LoadImageW(
            hinst: isize,
            name: *const u16,
            img_type: u32,
            cx: i32,
            cy: i32,
            fu_load: u32,
        ) -> isize;
        fn SendMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        #[cfg(target_pointer_width = "64")]
        fn SetClassLongPtrW(hwnd: isize, index: i32, new_long: isize) -> isize;
        #[cfg(target_pointer_width = "32")]
        fn SetClassLongW(hwnd: isize, index: i32, new_long: i32) -> i32;
    }

    unsafe fn set_class_icon(hwnd: isize, index: i32, hicon: isize) {
        #[cfg(target_pointer_width = "64")]
        {
            let _ = SetClassLongPtrW(hwnd, index, hicon);
        }
        #[cfg(target_pointer_width = "32")]
        {
            let _ = SetClassLongW(hwnd, index, hicon as i32);
        }
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            dw_attribute: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    pub fn enable_high_dpi() {
        let app_id: Vec<u16> = "com.kino.player\0".encode_utf16().collect();
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = SetCurrentProcessExplicitAppUserModelID(app_id.as_ptr());
        }
    }

    pub fn apply_rounded_window(cc: &eframe::CreationContext<'_>) {
        let Ok(handle) = cc.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win) = handle.as_raw() else {
            return;
        };
        let hwnd = win.hwnd.get();
        let dark: u32 = 1;
        let corner: u32 = DWMWCP_ROUND;
        let border_color: u32 = DWMWA_COLOR_NONE;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&border_color as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let hinst = GetModuleHandleW(core::ptr::null());
            let icon_res = 1usize as *const u16;
            let dpi = GetDpiForWindow(hwnd).max(96);
            let big_px = GetSystemMetricsForDpi(SM_CXICON, dpi).max(32);
            let small_px = GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16);
            let big = LoadImageW(hinst, icon_res, IMAGE_ICON, big_px, big_px, LR_SHARED);
            if big != 0 {
                set_class_icon(hwnd, GCLP_HICON, big);
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_BIG, big);
            }
            let small = LoadImageW(hinst, icon_res, IMAGE_ICON, small_px, small_px, LR_SHARED);
            if small != 0 {
                set_class_icon(hwnd, GCLP_HICONSM, small);
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_SMALL, small);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn load_window_icon() -> egui::IconData {
    // Pass empty IconData so eframe skips both its default "e" icon and
    // AppTitleIconSetter, keeping our multi-resolution Win32 .ico resource intact.
    egui::IconData::default()
}

#[cfg(not(target_os = "windows"))]
fn load_window_icon() -> egui::IconData {
    image::load_from_memory(APP_ICON_PNG)
        .map(|img| {
            let rgba = img.to_rgba8();
            let (width, height) = rgba.dimensions();
            egui::IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            }
        })
        .unwrap_or_default()
}

#[cfg(target_os = "windows")]
fn extract_hwnd(cc: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = cc.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win) => Some(win.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

#[cfg(not(target_os = "windows"))]
fn extract_hwnd(_cc: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    None
}

fn main() -> eframe::Result<()> {
    #[cfg(target_os = "windows")]
    win32::enable_high_dpi();

    let initial_files: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();

    let viewport = egui::ViewportBuilder::default()
        .with_app_id("kino")
        .with_inner_size([1100.0, 700.0])
        .with_min_inner_size([640.0, 420.0])
        .with_decorations(false)
        .with_transparent(!cfg!(target_os = "windows"))
        .with_resizable(true)
        .with_drag_and_drop(true)
        .with_icon(Arc::new(load_window_icon()));

    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        depth_buffer: 0,
        stencil_buffer: 0,
        multisampling: 0,
        ..Default::default()
    };

    eframe::run_native(
        "Kino",
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "windows")]
            win32::apply_rounded_window(cc);
            ui::configure_theme(&cc.egui_ctx);
            let max_texture_side = cc
                .gl
                .as_ref()
                .map(|gl| unsafe {
                    eframe::glow::HasContext::get_parameter_i32(
                        gl.as_ref(),
                        eframe::glow::MAX_TEXTURE_SIZE,
                    )
                })
                .filter(|&v| v > 0)
                .map(|v| v as u32);
            let gpu_interop = cc
                .gl
                .as_ref()
                .is_some_and(|gl| video_renderer::gpu_interop_supported(gl.as_ref()));
            let hwnd = extract_hwnd(cc);
            Ok(Box::new(ui::MediaPlayerApp::new(
                &cc.egui_ctx,
                initial_files,
                max_texture_side,
                gpu_interop,
                hwnd,
            )))
        }),
    )
}
