#!/usr/bin/env python3
"""Updates Scoop and WinGet manifests from Cargo.toml + SHA256SUMS.txt or zip.

Usage:
    python tools/update_manifests.py --checksums artifacts/SHA256SUMS.txt
    python tools/update_manifests.py --zip dist/RustMySpotify-win64.zip
    python tools/update_manifests.py --check
"""
import argparse
import datetime
import hashlib
import json
import re
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PACKAGE_ID = "yvs1n.RustMySpotify"
REPO = "https://github.com/yvs1n/rustmyspotify"
ASSET_NAME = "RustMySpotify-win64.zip"
MANIFEST_VERSION = "1.10.0"
SCHEMA = "https://aka.ms/winget-manifest.{kind}.{version}.schema.json"

SHORT_DESC = (
    "Lightweight standalone desktop wrapper for Spotify powered by Rust, "
    "native WebView2, and Brave's adblock engine."
)
DESCRIPTION = (
    "RustMySpotify wraps Spotify Web inside the OS native WebView (WebView2 on Windows, "
    "WKWebView on macOS, WebKitGTK on Linux) instead of bundling another Chromium runtime. "
    "It includes Brave's Rust adblock filter engine, a separated 38px titlebar, per-app WASAPI "
    "volume mixing, taskbar media controls and progress, jump lists, optional spotdl handoff, "
    "and SHA-256 verified updates."
)
TAGS = ["music", "spotify", "rust", "webview2", "adblock", "desktop", "player"]
SCOOP_NOTES = [
    "Settings, adblock cache, and crash logs live in %LOCALAPPDATA%\\RustMySpotify.",
    "Update with 'scoop update rustmyspotify'.",
]


def q(s: str) -> str:
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def header(kind: str) -> str:
    return f"# yaml-language-server: $schema={SCHEMA.format(kind=kind, version=MANIFEST_VERSION)}\n"


def block(text: str, indent: str = "  ") -> str:
    return "\n".join(indent + line for line in text.splitlines())


def read_cargo_version() -> str:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"', text, re.M)
    if not m:
        sys.exit("version not found in Cargo.toml")
    return m.group(1)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest().lower()


def sha256_from_checksums(path: Path, asset_name: str) -> str:
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        parts = line.strip().split()
        if len(parts) >= 2:
            digest = parts[0]
            name = parts[1].lstrip("*").replace("\\", "/").rsplit("/", 1)[-1]
            if name == asset_name and re.fullmatch(r"[0-9a-fA-F]{64}", digest):
                return digest.lower()
    sys.exit(f"{asset_name} digest not found in {path}")


def winget_files(version: str, sha: str, date: str) -> dict[str, str]:
    url = f"{REPO}/releases/download/v{version}/{ASSET_NAME}"
    notes = f"{REPO}/releases/tag/v{version}"
    ident = f"PackageIdentifier: {PACKAGE_ID}\nPackageVersion: {version}\n"
    tail = lambda kind: f"ManifestType: {kind}\nManifestVersion: {MANIFEST_VERSION}\n"
    return {
        f"{PACKAGE_ID}.yaml": (
            header("version") + ident + "DefaultLocale: en-US\n" + tail("version")
        ),
        f"{PACKAGE_ID}.installer.yaml": (
            header("installer")
            + ident
            + "MinimumOSVersion: 10.0.17763.0\n"
            + "InstallerType: zip\n"
            + "NestedInstallerType: portable\n"
            + "NestedInstallerFiles:\n"
            + "- RelativeFilePath: rustmyspotify.exe\n"
            + "  PortableCommandAlias: rustmyspotify\n"
            + f"ReleaseDate: {date}\n"
            + "Installers:\n"
            + "- Architecture: x64\n"
            + f"  InstallerUrl: {url}\n"
            + f"  InstallerSha256: {sha.upper()}\n"
            + tail("installer")
        ),
        f"{PACKAGE_ID}.locale.en-US.yaml": (
            header("defaultLocale")
            + ident
            + "PackageLocale: en-US\n"
            + "Publisher: yvs1n\n"
            + "PublisherUrl: https://github.com/yvs1n\n"
            + f"PublisherSupportUrl: {REPO}/issues\n"
            + "Author: Yassin\n"
            + "PackageName: RustMySpotify\n"
            + f"PackageUrl: {REPO}\n"
            + "License: MIT\n"
            + f"LicenseUrl: {REPO}/blob/main/LICENSE\n"
            + f"ShortDescription: {q(SHORT_DESC)}\n"
            + "Description: |-\n"
            + block(DESCRIPTION)
            + "\n"
            + "Moniker: rustmyspotify\n"
            + "Tags:\n"
            + "".join(f"- {t}\n" for t in TAGS)
            + f"ReleaseNotesUrl: {notes}\n"
            + tail("defaultLocale")
        ),
    }


def scoop_manifest(version: str, sha: str) -> dict:
    return {
        "version": version,
        "description": SHORT_DESC,
        "homepage": REPO,
        "license": "MIT",
        "notes": SCOOP_NOTES,
        "architecture": {
            "64bit": {
                "url": f"{REPO}/releases/download/v{version}/{ASSET_NAME}",
                "hash": sha,
            }
        },
        "bin": "rustmyspotify.exe",
        "shortcuts": [["rustmyspotify.exe", "RustMySpotify"]],
        "checkver": "github",
        "autoupdate": {
            "architecture": {
                "64bit": {
                    "url": f"{REPO}/releases/download/v$version/{ASSET_NAME}"
                }
            },
            "hash": {
                "url": "$baseurl/SHA256SUMS.txt",
                "regex": "$sha256\\s+$basename",
            },
        },
    }


def validate(scoop_path: Path, winget_dir: Path | None, version: str, sha: str | None) -> list[str]:
    problems = []
    try:
        s = json.loads(scoop_path.read_text(encoding="utf-8"))
        if s.get("version") != version:
            problems.append(f"{scoop_path.name}: version {s.get('version')} != {version}")
        if sha is not None and s.get("architecture", {}).get("64bit", {}).get("hash") != sha:
            problems.append(f"{scoop_path.name}: 64bit hash mismatch")
    except Exception as exc:  # noqa: BLE001
        problems.append(f"{scoop_path.name}: {exc}")

    if winget_dir and winget_dir.exists():
        try:
            import yaml
        except ImportError:
            yaml = None
        for p in sorted(winget_dir.glob("*.yaml")):
            text = p.read_text(encoding="utf-8")
            if f"PackageVersion: {version}" not in text:
                problems.append(f"{p.name}: PackageVersion mismatch")
            if yaml is not None:
                try:
                    doc = yaml.safe_load(text)
                    if doc.get("PackageIdentifier") != PACKAGE_ID:
                        problems.append(f"{p.name}: wrong PackageIdentifier")
                except Exception as exc:  # noqa: BLE001
                    problems.append(f"{p.name}: {exc}")
    return problems


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--version", help="version without leading v (default Cargo.toml)")
    ap.add_argument("--checksums", type=Path, help="path to SHA256SUMS.txt")
    ap.add_argument("--zip", type=Path, help="path to RustMySpotify-win64.zip")
    ap.add_argument("--date", default=datetime.date.today().isoformat(), help="YYYY-MM-DD")
    ap.add_argument("--keep-old", action="store_true", help="keep older winget version dirs")
    ap.add_argument("--check", action="store_true", help="validate existing manifests only")
    args = ap.parse_args()

    version = (args.version or read_cargo_version()).lstrip("v")
    scoop_path = ROOT / "bucket" / "rustmyspotify.json"
    winget_base = ROOT / "packaging" / "winget" / PACKAGE_ID
    winget_dir = winget_base / version

    if args.check:
        problems = validate(scoop_path, winget_dir if winget_dir.exists() else None, version, None)
        if problems:
            for p in problems:
                print("PROBLEM:", p)
            return 1
        print(f"Manifests valid for v{version}")
        return 0

    if args.checksums:
        sha = sha256_from_checksums(args.checksums, ASSET_NAME)
    elif args.zip:
        sha = sha256_file(args.zip)
    else:
        default_zip = ROOT / "dist" / ASSET_NAME
        if not default_zip.exists():
            sys.exit("pass --checksums <SHA256SUMS.txt> or --zip <RustMySpotify-win64.zip>")
        sha = sha256_file(default_zip)

    if not args.keep_old and winget_base.exists():
        for old in winget_base.iterdir():
            if old.is_dir() and old.name != version:
                shutil.rmtree(old)
    winget_dir.mkdir(parents=True, exist_ok=True)
    for name, content in winget_files(version, sha, args.date).items():
        (winget_dir / name).write_text(content, encoding="utf-8", newline="\n")

    scoop_path.parent.mkdir(exist_ok=True)
    scoop_path.write_text(
        json.dumps(scoop_manifest(version, sha), indent=4, ensure_ascii=False) + "\n",
        encoding="utf-8",
        newline="\n",
    )

    problems = validate(scoop_path, winget_dir, version, sha)
    if problems:
        for p in problems:
            print("PROBLEM:", p)
        return 1
    print(f"Updated manifests for RustMySpotify v{version} ({sha})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
