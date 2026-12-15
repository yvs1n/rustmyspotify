<div align="center">

<img src="docs/assets/logo-rusted.svg" alt="RustMySpotify logo" width="104" height="104" />

# RustMySpotify

**Native desktop wrapper for Spotify written in Rust (`tao` + `wry`), keeping the stock Spotify interface cleanly framed under a separated 38px OS bar.**

<p>
<a href="https://github.com/yvs1n/rustmyspotify/releases/latest"><img src="https://img.shields.io/github/v/release/yvs1n/rustmyspotify?style=for-the-badge&color=B56B3B&label=RELEASE" alt="Latest Release"/></a>
<a href="https://github.com/yvs1n/rustmyspotify/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/yvs1n/rustmyspotify/ci.yml?branch=main&style=for-the-badge&label=CI" alt="CI Status"/></a>
<a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024-A96136?style=for-the-badge&logo=rust&logoColor=white" alt="Built with Rust 2024"/></a>
<img src="https://img.shields.io/badge/Platforms-Windows%20%E2%80%A2%20macOS%20%E2%80%A2%20Linux-1C1A19?style=for-the-badge" alt="Windows, macOS, and Linux"/>
<a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-4D4D4D?style=for-the-badge" alt="MIT License"/></a>
</p>

<p>
<a href="https://rustmyspotify.yassinr.me/">Website</a> · <a href="https://github.com/yvs1n/rustmyspotify/releases/latest">Releases</a>
</p>

<img src="docs/assets/app-showcase.png" alt="RustMySpotify running Spotify Web under a separated native Rust top bar on Windows" width="900" />

</div>

---

## Architecture & What Lives in Rust

Instead of embedding a custom Electron/Chromium bundle or rewriting Spotify's UI in thousands of lines of JavaScript, RustMySpotify keeps **all host logic in Rust** (~5,200 lines across 11 Rust modules) and uses a tiny external DOM/CSS bridge (`src/assets/spotify_bridge.js` + `spotify_clean.css`) solely for browser hooks that OS webviews cannot reach natively:

| Module | Responsibility |
| :--- | :--- |
| [`src/main.rs`](src/main.rs) | Dual-WebView bounds management (38px top bar + lower Spotify viewport on Windows/Linux), window geometry persistence, tray/taskbar/lifecycle loop |
| [`src/adblock_engine.rs`](src/adblock_engine.rs) | Request filtering via Brave's Rust [`adblock`](https://crates.io/crates/adblock) crate serialized as a disk flatbuffer, keeping Widevine EME + `audio-fa.scdn.co` intact |
| [`src/platform.rs`](src/platform.rs) | Windows Core Audio per-app mixer (`IAudioSessionManager2` / `ISimpleAudioVolume`), Win32 `AppUserModelID` + `ITaskbarList3` thumbnail transport toolbar, `spotdl` folder/terminal launch, Win32 window screenshot capture |
| [`src/ipc.rs`](src/ipc.rs) | Strongly-typed `IpcCommand` (`FromStr`) bridge parser & GitHub Issue template URL builder |
| [`src/shortcuts.rs`](src/shortcuts.rs) | Single-source Rust `SHORTCUTS` registry that generates the `?` Keyboard Controls modal |
| [`src/icon.rs`](src/icon.rs) / [`src/icon_math.rs`](src/icon_math.rs) | Procedural RGBA window, tray, and taskbar glyph generation |
| [`src/scripts.rs`](src/scripts.rs) | Injected JS/CSS bridge (`include_str!` pins the assets), URL allowlists, and state-sync script builders |
| [`src/updater.rs`](src/updater.rs) + [`src/sha256.rs`](src/sha256.rs) | Startup GitHub Releases check, SHA-256 verification against the release's `SHA256SUMS.txt`, OS header check (`MZ` / Mach-O / ELF), re-validation and swap on exit |
| [`src/state.rs`](src/state.rs) | Window geometry & clamped user settings persistence |

### Measured Footprint (Windows 11 x64, `v0.3.0`)

- **Compiled release binary (`rustmyspotify.exe`):** `3.63 MB`
- **Rust host process (`rustmyspotify.exe`):** `5.9 MB` private bytes (`53.4 MB` working set with shared OS DLLs)
- **Embedded WebView2 runtime processes (Spotify React UI + GPU + Network/Utility + 38px bar):** `~783 MB` total private commit while active (`359.9 MB` across 3 Renderers, `216.2 MB` across 2 GPU processes, `97.8 MB` Browser main, `82.6 MB` Utility, `27.0 MB` Network); drops renderer commitment via `MemoryUsageLevel::Low` when minimized or hidden to tray.

---

## Listening preview on this branch

Press **Y** to open lyrics. Choose **Expand** for artwork and playback controls or **Focus** for a full-window lyric view. **F** switches between the two. The player uses timed word fills when the provider supplies them, highlights whole lines for line-only timestamps and leaves plain lyrics free to scroll.

![Expanded listening view with sample artwork and lyrics](docs/assets/listening-preview.png)

*The branch UI running in an offline test with fictional media. The public release may differ.*

- Click a timed line to seek, including while paused. Use the arrow keys on a focused line and press Enter to jump.
- Scroll ahead to pause following for three seconds. Choose **Follow song** to return immediately.
- Open **•••** for romanization, timing offsets, refresh and sharing. The system reduced-motion setting disables gliding and uses stepped word highlights.
- **Ctrl+K** opens commands without losing the lyric view. **Ctrl+M** toggles the mini player. Its Wide and Square modes can fetch lyrics even when the drawer is closed.
- On Windows, search for **Taskbar progress** in the command palette to switch the indicator on or off.

For an offline UI check, install Python Playwright and run `python tools/listening_check.py` with Edge installed. Set `RMS_BROWSER=chromium` for Playwright Chromium.

## Controls & Views

<p align="center">
<img src="docs/assets/view-controls.png" alt="RustMySpotify app volume mixer popover, account tier status, spotdl controls, and direct GitHub bug/feature actions" width="49%" />
<img src="docs/assets/view-shortcuts.png" alt="RustMySpotify keyboard shortcuts modal rendered from src/shortcuts.rs" width="49%" />
</p>

- **Separated Top Bar (Windows & Linux):** `titlebar_webview` renders cleanly above `spotify_webview` so Spotify reloads and responsive width never overlap window controls.
- **Stock Spotify Cleanup:** Swaps Spotify's navbar mark with the RustMySpotify emblem, strips download-app nags, and detects Free vs. Premium accounts to hide "Explore Premium" prompts cleanly.
- **Full Keyboard Control & Navigation:** Press **`?`** (or **`Ctrl+/`**) anywhere for the Rust-generated shortcuts modal:

| Category | Keys | Action |
| :--- | :--- | :--- |
| **Playback** | `Space`, `K` | Play / Pause (outside text/search inputs) |
| **Track Skip** | `N`, `Ctrl+→`, `>` / `P`, `Ctrl+←`, `<` | Next / Previous track |
| **Seek** | `L`, `Shift+→`, `]` / `J`, `Shift+←`, `[` | Seek forward `+10s` / rewind `-10s` |
| **Jump Position** | `0` – `9` | Seek to `0%` – `90%` |
| **Volume & Mute** | `+` / `=`, `Shift+↑` / `-`, `Shift+↓`, `M` | App Volume `+5%` / `-5%`, Toggle Mute |
| **Playback Modes** | `S` / `R` / `Enter` | Shuffle / Repeat / Play focused track row |
| **Views & Tools** | `/`, `Ctrl+K`, `Q`, `Y`, `V`, `D`, `B` | Search, Commands, Queue, Lyrics, Now Playing View, `spotdl`, Ad Shield |
| **Regions & Grid** | `F6` / `Shift+F6`, `F10` / `Alt+T`, `↑ ↓ ← →` | Cycle Sidebar ↔ Main ↔ Player ↔ Top Bar; 2D spatial arrow navigation |
| **History & Jumps** | `Alt+1`–`5`, `Alt+←` / `→`, `Esc`, `?` | Jump Home / Search / Liked / New / Playlists, Back/Fwd, close overlay, shortcuts sheet |

---

## Downloads

Prebuilt binaries for Windows, macOS, and Linux are published automatically on [GitHub Releases](https://github.com/yvs1n/rustmyspotify/releases/latest):

| Platform | Runtime | Release Asset |
| :--- | :--- | :--- |
| **Windows (x64)** | Edge WebView2 (built-in) | [`RustMySpotify-win64.zip`](https://github.com/yvs1n/rustmyspotify/releases/latest/download/RustMySpotify-win64.zip) / [`rustmyspotify.exe`](https://github.com/yvs1n/rustmyspotify/releases/latest/download/rustmyspotify.exe) |
| **macOS (Apple Silicon / ARM64)** | Apple WKWebView (built-in) | [`RustMySpotify-macos-arm64.tar.gz`](https://github.com/yvs1n/rustmyspotify/releases/latest/download/RustMySpotify-macos-arm64.tar.gz) |
| **macOS (Intel / x64)** | Apple WKWebView (built-in) | [`RustMySpotify-macos-x64.tar.gz`](https://github.com/yvs1n/rustmyspotify/releases/latest/download/RustMySpotify-macos-x64.tar.gz) |
| **Linux (x64)** | WebKitGTK 4.1 + GTK3 | [`RustMySpotify-linux-x64.tar.gz`](https://github.com/yvs1n/rustmyspotify/releases/latest/download/RustMySpotify-linux-x64.tar.gz) |

Every release ships `SHA256SUMS.txt` for binary verification.

> **macOS Gatekeeper note:** Builds are ad-hoc signed (`codesign --force --deep --sign -`). If macOS quarantines the archive:
> ```bash
> xattr -cr RustMySpotify.app && open RustMySpotify.app
> ```

### Install & first run

**Windows (x64)** — Download `RustMySpotify-win64.zip`, extract it anywhere, and run `rustmyspotify.exe`. Requires the Microsoft Edge WebView2 runtime (preinstalled on Windows 11 and most Windows 10 systems). If SmartScreen warns about an unrecognized app: More info → Run anyway.

**macOS (Apple Silicon / Intel)** — Download `RustMySpotify-macos-arm64.tar.gz` (Apple Silicon) or `RustMySpotify-macos-x64.tar.gz` (Intel), extract it, and open the app. If Gatekeeper blocks the first launch, run `xattr -cr <path-to-app> && open <path-to-app>` once.

**Linux (x64)** — Download `RustMySpotify-linux-x64.tar.gz`, extract it, make the binary executable (`chmod +x rustmyspotify`), and run it. Requires WebKitGTK 4.1 and GTK3 at runtime.

**First launch** — Sign in with your Spotify account in the embedded web view; your session persists between launches. Press the shortcuts key (see Controls & Views) for the full keyboard map.

### Optional: `spotdl` Downloads

If you want to use the titlebar Download button:

```bash
pip install spotdl
```

Ensure `spotdl` and `ffmpeg` are on your `PATH`.

---

## Building from Source

Requires the **Rust 2024** toolchain:

```bash
git clone https://github.com/yvs1n/rustmyspotify.git
cd rustmyspotify
cargo test --locked
cargo build --release --locked
```

On **Ubuntu / Debian**, install WebKitGTK 4.1 + GTK3 development libraries first:

```bash
sudo apt-get update && sudo apt-get install -y \
  libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
  libsoup-3.0-dev librsvg2-dev libxdo-dev
```

---

## Credits & Acknowledgements

- **ShadeTube (`shadesofdeath/ShadeTube`):** Several architecture and OS integration designs (crash-safe atomic persistence, event-driven Windows audio focus, taskbar progress & Jump Lists, Discord IPC, smart song notifications, AI-artist content filtering, romanization, and keyless lyrics waterfall) are adapted from or inspired by [ShadeTube](https://github.com/shadesofdeath/ShadeTube) under the BSD 4-Clause License. **This product includes software developed by shadesofdeath.** See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for full license text and community dataset notices.

---

## Disclaimer

Independent open-source wrapper by [yassinr.me](https://yassinr.me) under the [MIT License](LICENSE). Not affiliated with Spotify AB. Wraps `open.spotify.com` in your OS webview runtime.
