<img src="assets/icon.svg" width="96" alt="">

# claude-meter

A tiny Windows tray app, written in Rust, that always shows how much of your Claude plan's usage you have left: the 5-hour session limit and the weekly limit. It works whether you chat in the Claude desktop app or on claude.ai.

> **Status:** Milestone 2 is done: tray icon, floating badge, background polling, sign-in from the tray, and start with Windows.

## Install
1. Download [`claude-meter.exe`](https://github.com/stvdn/claude-meter/releases/latest/download/claude-meter.exe) from the [latest release](https://github.com/stvdn/claude-meter/releases/latest). There is no installer.
2. Put it in a folder where it can stay: **Start with Windows** remembers the exe's location, so turn that option off and on again if you move it.
3. Run it, and sign in to claude.ai in the window that opens.

The exe isn't code-signed, so Windows SmartScreen may say "Windows protected your PC". If you downloaded it from the link above, choose **More info**, then **Run anyway**.

It needs 64-bit Windows with the WebView2 runtime, which is built into Windows 11. On Windows 10, [install it from Microsoft](https://developer.microsoft.com/microsoft-edge/webview2/) if the sign-in window doesn't open.

To update, quit claude-meter from its menu and replace the exe with the new one.

## What you see
- **Tray icon:** your session percent on a green, amber or red tile (whichever limit is most urgent sets the color), with the weekly percent as a bar along the bottom. A gray tile means the last update failed, and `?` means you're signed out.
- **Flyout:** left-click the tray icon for a panel with a card for the session and the week: time left until the reset and its clock time, percent used and left, and a bar that shows how much of the window has passed (gray, with a white "now" tick) behind how much you've used (color). A pill and one sentence say whether you're under or ahead of pace, for example "At this rate you hit 100% around 3:52 PM, 38m before the reset." Below them are any extra limits claude.ai reports (for example a weekly cap on one model) and which products used this week's allowance (for example "Claude Code 88% · Cowork 12%"). The refresh button updates now. Click away or press Esc to close it.
- **Tooltip and menu:** time left and reset time for each limit, plus a line when you're on track to run out before the reset ("Ahead of pace: limit ~3:52 PM"). Right-click the tray icon for the menu.
- **Floating badge:** a small always-on-top window with a row per limit: percent, time left, the same time-passed bar, and the reset time or a pace warning under it. Drag it anywhere, and right-click it for the menu. **Compact badge** shrinks it to one line led by the session countdown ("2h 14m | 72% wk 61%"), or "Back at 4:30 PM" once you hit the limit.
- **Menu:** Refresh now, Open usage page, Sign in / Sign out, Show badge, Compact badge, Start with Windows, Quit.

**Pace** compares usage with time: the session window is 5 hours and the weekly ones 7 days, so from the reset time claude-meter knows how much of each window has passed. If you keep using Claude at the rate so far, it projects when you'd reach 100%. "Ahead of pace" means that comes before the reset. In the first 5% of a window it says "Too early to tell". Countdowns redraw every 30 seconds.

## Goals
- Under 10 MB of RAM and about 0% CPU when idle: no async runtime and no GUI framework. (Measured: about 5 MB private memory and 0 CPU between polls.)
- One-time sign-in in a small claude.ai login window. The session is stored in Windows Credential Manager, never in a file.

## Build
Requires Rust (`winget install Rustlang.Rustup`), the Visual Studio C++ build tools that Rust's MSVC toolchain needs, and the WebView2 runtime (built into Windows 11).

```bash
cargo test
cargo run                        # run in the system tray (signs in on first run)
cargo run -- --once              # print current usage once and exit
cargo run -- --logout            # forget the saved session
cargo build --release            # target\release\claude-meter.exe, no console window
```

Every pull request runs these checks on GitHub Actions (`.github/workflows/ci.yml`). To run them yourself:

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Google, Apple and email sign-in all work in the sign-in window.

The app icon is drawn in `assets/icon.svg`, with a bolder `assets/icon-small.svg` for sizes under 32 px. `assets/icon.ico` holds both as pictures from 16 to 256 px, and `build.rs` puts it into the exe. After changing an SVG, export the `.ico` again.

## Release
Pushing a version tag builds the exe on GitHub Actions (`.github/workflows/release.yml`) and publishes it as a GitHub release.

1. Set `version` in `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and merge both to `main`.
2. Tag that commit on `main` and push the tag. It has to match the version:

```bash
git tag v0.1.0
git push origin v0.1.0
```

## How it works
claude.ai's Settings → Usage page reads `GET /api/organizations/{org}/usage?via=plan`. claude-meter calls the same endpoint with your session cookie, once a minute by default (`interval_secs` in the config, never below 30 seconds), and backs off up to 10 minutes after errors. It's an undocumented endpoint, so parsing is tolerant and may need updates if claude.ai changes it.

## Architecture
A layered monolith with the business logic in the middle. The application layer defines traits (ports) for everything it needs from outside, and the infrastructure layer implements them, so the core is tested with fakes instead of the network or Windows.

```mermaid
flowchart TD
    main["main.rs<br/>composition root"] --> presentation
    main --> infrastructure
    presentation["presentation/<br/>tray · flyout · badge · render · format · login window · cli"] --> application
    infrastructure["infrastructure/<br/>claude.ai API · Credential Manager · config file · registry"] -- implements ports --> application
    application["application/<br/>poller · state · settings · ports"] --> domain
    domain["domain/<br/>Usage · Window · Level · Pace"]
```

| Layer | Holds | Depends on |
| --- | --- | --- |
| `domain/` | Usage windows, limits, urgency levels and thresholds, and pace (time passed in a window and when usage would run out). Pure, no I/O | nothing |
| `application/` | Use cases: the poll and backoff loop (`poller.rs`), app state and sign-in/out (`state.rs`), settings data, and the ports (`ports.rs`: `UsageSource`, `SessionStore`, `SettingsStore`, `Autostart`) | domain |
| `infrastructure/` | Adapters: claude.ai over HTTP (`ureq`, tolerant JSON parsing), Windows Credential Manager, `%APPDATA%\claude-meter\config.toml`, the per-user `Run` registry value | application, domain |
| `presentation/` | Tray icon and menu, flyout, floating badge (`softbuffer`, `tiny-skia`, Segoe UI via `ab_glyph`), text formatting, WebView2 sign-in window, `--once`/`--logout` | application, domain |
| `main.rs` | Picks the real adapters and hands them to the presentation layer | everything |

`tests/architecture.rs` fails the build if a layer imports one it shouldn't, or if `domain/` or `application/` use UI, HTTP or Windows crates.

Not affiliated with Anthropic.
