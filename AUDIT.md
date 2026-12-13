# RustMySpotify — Full Project Audit (Dec 2026)

> **Status (v0.3.4):** Priority items 1–3 are fixed — the LICENSE file now exists, the updater verifies SHA-256 digests against `SHA256SUMS.txt` with apply-time re-validation, and CI enforces rustfmt/clippy/cargo-audit plus a tag↔Cargo.toml version guard. CI is green on Windows, macOS, and Linux, and the dependency audit passes. v0.3.4 fixes the empty right-sidebar grid skeleton, adds automatic Windows audio/Bluetooth output switching and multi-endpoint WASAPI volume sync, removes passive hover volume snapping, and refines keyboard navigation. Remaining findings below are still valid as of this version.

Scope: all 10 Rust modules (~4,632 lines), build.rs, JS/CSS bridge assets, CI/release workflows, docs website, repo hygiene, and product positioning. All findings verified against the working tree at `bc71a86` (v0.3.0).

---

## Verdict

This is an unusually disciplined solo project. The dependency minimalism (4 runtime crates), the security posture of the JS bridge, honest README numbers that survive verification, and 3-OS CI that smoke-tests packaging are things many larger projects lack. The two areas that need real work: **the updater's integrity model** and **repo/legal hygiene (missing LICENSE)**.

---

## What's genuinely good

1. **Dependency minimalism is a real strength.** Only `adblock`, `tao`, `wry`, `tray-icon` + platform-gated `windows`/`webview2-com`/`gtk`. No tokio, no serde, no anyhow — tiny supply-chain surface and a 3.63 MB binary (`lto="thin"`, `opt-level="s"`, strip, 1 CGU — well-tuned release profile).
2. **The JS bridge security design is correct.** No `eval`/`new Function` anywhere; page-derived strings go through `textContent`; injected scripts are `include_str!` statics; permission handler is deny-by-default; non-allowlisted navigation pushes to the OS browser. This invariant is worth documenting and preserving.
3. **IPC parsing is robust.** Strict exact-match command table, typed params with clamping (`u8` volume, `i16` delta clamped to ±100 so later arithmetic can't overflow), unknown commands error, rejection tests included. `spotdl:` URLs are double-sanitized with a strict allowlist + ID charset check — well tested, including injection attempts.
4. **Settings/geometry persistence clamps everything** (x/y, width, height, volume) and is tested.
5. **The updater is honestly documented** — README describes exactly what the code does (magic-byte check, stage-beside-binary, exit swap), and the site FAQ matches the implementation precisely.
6. **CI/release engineering above average for a hobby repo:** `--locked` builds everywhere, committed `Cargo.lock`, `fail-fast: false`, target-keyed rust-cache, 4-target release matrix, scoped `permissions: contents: write`, SHA256SUMS shipped, macOS bundling+codesign smoke-tested on every push.
7. **README accuracy is verifiable.** "~4,600 lines across 10 modules" → actual count is 4,632 across exactly 10 files. Module table matches reality. Issue templates are structured YAML forms.
8. **The docs website is hand-rolled but professional:** schema.org JSON-LD, OG/Twitter meta, sitemap with image extensions, `llms.txt`, accessibility touches (skip link, aria labels, lazy loading), live version fetched from the GitHub Releases API.
9. **FFI code is mostly clean:** RAII handle guards in the WinHTTP updater path, non-Windows stubs keep `main.rs` cfg-free, COM callbacks sound, ~48 unsafe sites mostly justified.

---

## Critical issues (fix first)

### 1. No LICENSE file — [HIGH]
README badge (`README.md:14`), disclaimer (`README.md:128`), and the site's JSON-LD (`index.html:45`) all claim MIT — but there is no `LICENSE` file in the repo. Three broken/misleading links; legally the repo is "all rights reserved" while advertising MIT. Anyone who wants to use or fork the code has no license grant.
**Fix:** Add the standard MIT text with your copyright line. 30 seconds, fixes three broken claims at once.

### 2. Updater performs no cryptographic verification — [HIGH]
`is_valid_binary` (`updater.rs:97-123`) checks only magic bytes (`MZ`/ELF/Mach-O) and a 100 KB minimum size. That's a sanity check, not a security control. A compromised release asset or maintainer token = full RCE on every user at next update. Compounding it:
- `WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS` (`updater.rs:273-274`) permits an https→http downgrade during download. Use `DISALLOW_HTTPS_TO_HTTP`.
- TOCTOU: the staged file is validated at download time only; `apply_staged_update` (`updater.rs:63-87`) re-checks nothing at apply time, hours later.
- Non-atomic two-rename swap: a crash between the renames leaves no binary at the canonical path with no recovery path.
- Concurrent update checks (startup + tray click) can race on `exe.new`.
- Hand-rolled JSON lacks `\uXXXX` decoding; first-matching-asset selection can pick the wrong `*.exe`.

**Fix (minimum):** verify SHA-256 against `SHA256SUMS.txt` — you already publish it — fetched over a separate HTTPS request; re-validate at apply time; switch the redirect policy; single copy+rename-into-place. **Better:** minisign/Ed25519 signature generated in `release.yml`, public key embedded in the binary.

### 3. Marketing ahead of implementation — [MEDIUM]
The site's release panel says "Microsoft Edge WebView2 runtime • **SHA256 verified**" (`index.html:729`). The updater never verifies any checksum. Either implement the verification (preferred) or change the copy. Same story: unsigned checksums, ad-hoc macOS signing (honestly disclosed, though).

---

## Code quality findings

| # | Severity | Location | Finding |
|---|---|---|---|
| 1 | Medium | main.rs (1,696 lines) | Untested god-module: tray dispatch, volume logic, update-apply, save-and-exit all inline in the event loop. 14-arg helpers (`apply_and_sync_volume`, `set_shield_enabled`) with 4 clippy `too_many_arguments` suppressions. Extract an `AppState` struct — kills the arg-packs and the ~10 identical call sites. |
| 2 | Medium | ~60 sites | Silent `let _ =` error swallowing + zero logging anywhere. A failed settings write, adblock cache write, or update stage is undiagnosable. Add a tiny log-to-file (or even `eprintln` under a debug env var) and return `Result` from `updater` instead of a single opaque `None`. |
| 3 | Medium | platform.rs:499-509 | Wndproc subclassed *before* `HOOK_STATE.set`; any message arriving in that gap returns `LRESULT(0)` without `CallWindowProcW` — dropped paint/destroy messages. Swap the order. |
| 4 | Low | scripts.rs:81-93, 97-100 | Toast/sync JS builders escape `"` and `\` but not newlines → malformed JS string literal, silently swallowed. Three divergent JS escapers exist (`js_quote`, `quote_js_string`, inline) — consolidate into one. |
| 5 | Low | adblock_engine.rs:179-191 | Cache digest covers rule text but not the serialized flatbuffer payload — tampered cache passes validation. Hash `MAGIC+digest+payload` on save. |
| 6 | Low | updater.rs:194-220, 172-192 | Hand-rolled JSON: no `\uXXXX` decoding; first-matching-asset selection could pick the wrong Windows asset. |
| 7 | Low | adblock_engine.rs:149, 207-244 | Substring host matching (`spotify.com`, `akamaized.net`) over-matches (`evilspotify.com`); fail-open direction is safe for playback but degrades blocking. |
| 8 | Low | state.rs:153-175 | `download_dir` written raw into `key=value` config — a path containing `\n` or `=` corrupts it. Non-atomic `fs::write` too (write-temp+rename is one line). |
| 9 | Low | scripts.rs:173-179 | `data:` URLs unconditionally allowed as in-app navigation while keeping the IPC bridge. Restrict or drop. |
| 10 | Low | build.rs:97 | Hardcoded stale fallback version `"0.2.5"`; build.rs's byte-formatting (PE version resource, icon DIB encoding) is entirely untested despite being pure functions. |
| 11 | Low | platform.rs:851-872 | macOS `objc_msgSend` via 8 `transmute`s — works for these signatures but is the most brittle code in the repo; `objc2`-style typed messaging would be safer. |
| 12 | Info | Cargo.toml | Each hand-rolled parser (JSON, semver, FNV-1a, .res writer) needs the tests serde would have given for free — that's the trade of 4-dep minimalism. |

### Test coverage
20 in-module tests across 8 modules — good instinct, wrong distribution. The hardest-to-test code (updater swap logic, IPC dispatch) is exactly the untested code, and both are testable with modest refactoring (`apply_staged_update` already takes paths — add a temp-dir test). `main.rs`, `build.rs`: zero tests.

---

## CI/CD & release engineering

| Severity | Finding |
|---|---|
| Medium | **No clippy, rustfmt, cargo-audit/deny anywhere** — the cheapest missing gates for a project that sells engineering rigor. |
| Medium | **Non-reproducible releases:** floating `@stable` toolchain (no `rust-toolchain.toml`), unpinned apt packages, ad-hoc signing. Two releases a month apart may compile under different rustc versions. |
| Medium | **No tag↔`Cargo.toml` version guard.** The updater compares `CARGO_PKG_VERSION` against the tag — push a tag without bumping Cargo.toml and every user's updater silently skips it. One CI step fixes this. |
| Medium | No `SECURITY.md` (with private vulnerability reporting) — notable for an app with a self-updating binary downloader. No `CONTRIBUTING.md` either. |
| Low | Actions pinned by tag, not SHA; stale defaults (`release.yml:12` → v0.2.0, `package_macos.sh` → 0.2.3); no CI concurrency group; `--deep` codesign deprecated. |
| Low | macOS update path swaps the bare binary inside the `.app` bundle → invalidates the (ad-hoc) bundle signature; post-update launches may trip Gatekeeper. Worth a README/FAQ note. |

---

## Website & docs

- **Medium:** "~8 MB Binary" (`index.html:431`) contradicts the README's 3.63 MB. One is wrong.
- Low: 20+ hardcoded `?v=0.3.0` cache-busting params and hardcoded "v0.3.0" copy in `app.js:207` — hand-bumped every release, easy to forget.
- Low: nav doesn't link the `#faq` section; sitemap `lastmod` is manual; README module table omits `scripts.rs`.
- Positives: FAQ accurately describes the updater, keyboard tables match `shortcuts.rs`, live version display, `llms.txt`.

---

## Repo hygiene & distribution

- **Missing:** LICENSE (critical, above), SECURITY.md, CONTRIBUTING.md, CHANGELOG.md (release notes auto-gen is acceptable), `rust-toolchain.toml`.
- `.gitattributes` too thin — add `* text=auto` plus binary exceptions.
- Your local `.cargo/config.toml` targets `x86_64-pc-windows-gnullvm` while CI/release uses `msvc` — what you ship and what you test locally differ in toolchain.
- **GitHub repo metadata is empty:** no description, no topics, no website link. For a project with a polished website and README, that's free discoverability left on the table (topics: `rust`, `spotify`, `webview`, `tauri-alternative`, `desktop-app`, `wry`, `tao`).

---

## Product-level recommendations

1. **Fix the update story end-to-end, then market it.** Implement SHA-256 (or signature) verification, re-validate at apply time, fix the redirect policy — then "SHA256 verified" becomes true and is a genuine differentiator vs. Electron Spotify clones.
2. **Reduce update friction on macOS.** In-bundle binary swap + ad-hoc signing means every update may re-trip Gatekeeper. A Sparkle-style flow (or at least re-codesigning + documenting it) would materially improve the macOS experience.
3. **Make failures visible.** Zero logging + silent `let _ =` means every user bug report will be guesswork. A small rotating log file (and a "show logs" item in the tray) turns "doesn't work" issues into fixable ones — it also feeds the bug-report issue template you already built.
4. **Split `main.rs` into an app-state struct + focused modules** (tray, update-flow, IPC dispatch). Not a rewrite — an extraction. It's the precondition for testing the most fragile logic.
5. **Add the cheap CI gates:** clippy `-D warnings`, fmt check, cargo-audit weekly, tag↔version guard. One afternoon.
6. **Harden the Linux story:** document/curl-fallback for minimal images, and consider an AppImage or `.deb` — tarballs are the least convenient Linux distribution format.
7. **Grow the audience:** fill in the GitHub About/topics/website, and consider a "why not Electron/Tauri" section — the 3.63 MB binary + ~6 MB host footprint is your strongest hook, and it's currently buried in a table row.

---

## Priority order

1. Add LICENSE (30s)
2. Updater: SHA-256 verify + redirect policy + apply-time re-validation
3. Tag↔Cargo.toml version guard + clippy/fmt/audit in CI
4. SECURITY.md + fix "SHA256 verified" copy (or make it true first)
5. Logging infrastructure + `Result` in updater
6. Extract AppState from main.rs + tests for updater swap / IPC dispatch / build.rs
7. Repo metadata (About, topics, website), CHANGELOG, `.gitattributes`
8. Website consistency (8 MB vs 3.63 MB), nav → FAQ, version param automation
