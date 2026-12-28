# Contributing to Kino

Thanks for your interest in contributing to Kino. Every bug report, suggestion, documentation improvement, and pull request helps make the player better.

## Ways to Contribute

- **Report a bug** if playback, audio, subtitles, playlists, or the interface behave unexpectedly.
- **Suggest a feature** or usability improvement.
- **Improve the documentation** if something in the README or guides is unclear or outdated.
- **Submit a pull request** for bug fixes, cleanup, or new features.

If you found a **security vulnerability**, do not open a public issue. Follow the private reporting steps in [SECURITY.md](SECURITY.md).

## Reporting Bugs and Suggesting Features

Open an issue on GitHub using the matching template:

- **Bug report**: include your operating system, Kino version, steps to reproduce, and what happened versus what you expected. If the problem only happens with a specific file, sharing the format or codec details (and a small sample when safe) helps a lot.
- **Feature request**: describe what you want to do, why it would be useful, and any ideas on how it should work.

## Getting Set Up

1. Fork the repository and clone your fork:
   ```bash
   git clone https://github.com/<your-username>/kino.git
   cd kino
   ```
2. Install the build dependencies for your platform (Rust, a C compiler, and FFmpeg development libraries). See the [Installing build dependencies](README.md#installing-build-dependencies) section in the README for exact commands on Windows, macOS, and Linux.
3. Build and run Kino:
   ```bash
   cargo build
   cargo run
   ```

## Making Changes

1. Create a new branch from `main` for your change:
   ```bash
   git checkout -b fix/short-description
   ```
2. Keep changes focused on one topic. Smaller, self-contained pull requests are easier to review and test.
3. Match the existing style of the codebase and documentation.
4. Before opening a pull request, run the same checks used by CI:
   ```bash
   cargo test
   cargo build --release
   ```

## Submitting a Pull Request

1. Push your branch to your fork and open a pull request against `main`.
2. In the description, explain:
   - What changed and why.
   - How you tested it (and on which operating system).
   - Screenshots or short clips if your change affects the interface.
3. GitHub Actions will automatically build and run tests on Linux, macOS, and Windows. Fix any failures that come up during the run or review.

## Good to Know

- Kino keeps startup fast and dependencies minimal by linking directly to FFmpeg's shared libraries rather than launching separate media tools.
- Preferences are stored locally as JSON (`settings.json`). If you add or rename a setting, make sure existing files still load cleanly with sensible defaults.
- When updating the README or user-facing docs, keep the wording clear and easy to follow for general users.

## License

By contributing to Kino, you agree that your contributions will be licensed under the [MIT License](LICENSE). Participation in this project is covered by the [Code of Conduct](CODE_OF_CONDUCT.md).
