# Security Policy

## Supported Versions

Only the latest released version of Kino receives security updates.

| Version | Supported |
| :--- | :---: |
| `0.1.x` | Yes |

## Reporting a Vulnerability

If you discover a security issue in Kino, **please do not open a public GitHub issue**.

Instead, report it privately using one of the following methods:

1. **GitHub Security Advisories** (preferred): Open a private report via the **Security → Advisories → Report a vulnerability** page on this repository.
2. **Email**: Send details to `pacostastichh@proton.me` with `[Kino Security]` in the subject line.

When reporting an issue, please include:

- A clear description of the vulnerability and its potential impact.
- Steps to reproduce or a minimal sample file (if safe to share).
- Your operating system, Kino version, and FFmpeg version (`ffmpeg -version`).

### Response Expectations

- You can expect an initial acknowledgment within **3–5 business days**.
- Confirmed issues will be investigated and addressed in a patch release as soon as practical, and reporters will be credited if desired.

## Scope & External Dependencies

- Kino bundles shared FFmpeg media libraries directly alongside the executable instead of launching external `ffmpeg` or `ffprobe` programs. Vulnerabilities inside FFmpeg itself, media codecs, or system audio drivers should be reported to their respective upstream projects (for example, the [FFmpeg security page](https://ffmpeg.org/security.html)).
- Keeping Kino updated ensures you receive the latest bundled media library updates when opening untrusted media files.
- Kino does not collect telemetry, create user accounts, or make outbound network requests on its own.
