# Security Policy

## Supported Versions

Only the latest release of Kino gets security updates.

| Version | Supported |
| :--- | :---: |
| `0.1.x` | Yes |

## Reporting a Vulnerability

Do not open a public GitHub issue for security bugs. Report them privately using either option:

1. Open a private report under **Security → Advisories → Report a vulnerability** on this repository (preferred).
2. Email `pacostastichh@proton.me` with `[Kino Security]` in the subject line.

Please include:

- What the bug is and what it could affect.
- Steps to reproduce it, or a small sample file if it is safe to share.
- Your operating system, Kino version, and FFmpeg version (`ffmpeg -version`).

### What to expect

We aim to reply within 3–5 business days. Confirmed issues will be fixed in a patch release when practical, and we will credit you if you would like.

## Scope & External Dependencies

- Kino bundles shared FFmpeg libraries next to the executable instead of launching separate `ffmpeg` or `ffprobe` programs. Report bugs in FFmpeg, codecs, or system audio drivers upstream (for example, on the [FFmpeg security page](https://ffmpeg.org/security.html)).
- Updating Kino also updates the bundled media libraries used when opening untrusted files.
- Kino does not collect telemetry or require user accounts. Starting with v0.1.2, its updater contacts GitHub to check for newer releases and downloads the installer only when you choose to update.
