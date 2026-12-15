# Changelog

## v0.3.5 — 2026-12-13
- **Ad Shield:** Block Spotify `/ads/`, `/ad-logic/`, `/ads-identity-web-enricher/`, and `/sponsoredplaylist/` endpoints and fast-forward/auto-end server-injected audio ad breaks instead of leaving them muted.

## v0.3.4 — 2026-12-11
- **Sidebar & Audio Switching:** Collapse empty right-sidebar skeleton cleanly and automatically rebind WebView2 audio output + per-app volume when Bluetooth/headset devices switch.

## v0.3.2 — 2026-12-09
- **Native Keyboard & Packaging:** Keep playback shortcuts active when the native window holds focus and ship cross-OS CI clippy fixes.

## v0.3.1 — 2026-12-07
- **Verified Updates & CI Gates:** Verify release binaries against `SHA256SUMS.txt` with apply-time re-validation, disallow HTTPS-to-HTTP downgrades, add MIT `LICENSE`, and enforce `rustfmt`/`clippy`/`cargo-audit` in CI.

## v0.3.0 — 2026-12-05
- **Modular Core & Stock Spotify UI:** Remove custom Fusion skin, extract `ipc` and `shortcuts` into dedicated Rust modules, and keep Spotify Web UI clean under the 38px native titlebar.
