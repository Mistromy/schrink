"""Collects the files for a release into release/, which installer.iss packs.

Run after `cargo build --release`:  python make_release.py

- release/: schrink.exe, its DLLs, LICENSE.txt, THIRD_PARTY_LICENSES.txt and README.md.
- symbols/<version>/schrink.pdb: kept for reading crash logs with symbolize.py; not shipped
  (the installer packs everything in release/, so it must not go there).

Files are copied, not moved, so target/release keeps working for `cargo run`.
"""
import re
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
BUILD = ROOT / "target" / "release"
OUT = ROOT / "release"


def version() -> str:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.M)
    return m.group(1) if m else "unknown"


def ask(question: str) -> bool:
    return input(f"{question} [y/N] ").strip().lower() in ("y", "yes")


def main() -> int:
    ver = version()
    exe = BUILD / "schrink.exe"
    if not exe.exists():
        print("target/release/schrink.exe not found. Run `cargo build --release` first.")
        return 1

    # A build older than the newest source file probably misses the latest changes.
    sources = [p for p in (ROOT / "src").rglob("*") if p.is_file()]
    sources += [ROOT / "Cargo.toml", ROOT / "build.rs"]
    newest = max(sources, key=lambda p: p.stat().st_mtime)
    if newest.stat().st_mtime > exe.stat().st_mtime:
        print(f"WARNING: {newest.relative_to(ROOT)} changed after the last release build.")
        if not ask("Use the old build anyway?"):
            print("Stopped. Run `cargo build --release` first.")
            return 1

    if OUT.exists() and any(OUT.iterdir()):
        count = sum(1 for _ in OUT.iterdir())
        print(f"WARNING: release/ already holds {count} items (probably an older release).")
        if not ask("Delete them and continue?"):
            print("Stopped. Nothing was changed.")
            return 1
        for item in OUT.iterdir():
            if item.is_dir():
                shutil.rmtree(item)
            else:
                item.unlink()
    OUT.mkdir(exist_ok=True)

    files = [exe] + sorted(BUILD.glob("*.dll"))
    for name in ("LICENSE.txt", "THIRD_PARTY_LICENSES.txt"):
        built = BUILD / name
        files.append(built if built.exists() else ROOT / name)
    files.append(ROOT / "README.md")

    missing = [f for f in files if not f.exists()]
    if missing:
        print("Missing, not copied: " + ", ".join(str(m.relative_to(ROOT)) for m in missing))
    for f in files:
        if f.exists():
            shutil.copy2(f, OUT / f.name)
            print(f"  release/{f.name}")

    pdb = BUILD / "schrink.pdb"
    if pdb.exists():
        dest = ROOT / "symbols" / ver
        dest.mkdir(parents=True, exist_ok=True)
        shutil.copy2(pdb, dest / pdb.name)
        print(f"  symbols/{ver}/schrink.pdb (keep it, don't ship it)")

    print(f"\nDone: Schrink {ver}. Next: build the installer from installer.iss.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
