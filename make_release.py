"""Collects the files for a release into release/, which installer.iss packs.

Run after `cargo build --release`:  python make_release.py
With --zip (or -z): also packs release/ into dist/schrink-<version>-windows-x64.zip, files
at the top of the zip (Windows already extracts into a folder named after the zip).

- release/: schrink.exe, its DLLs, LICENSE.txt, THIRD_PARTY_LICENSES.txt and README.md.
- symbols/<version>/schrink.pdb: kept for reading crash logs with symbolize.py; not shipped
  (the installer packs everything in release/, so it must not go there).

Files are copied, not moved, so target/release keeps working for `cargo run`.
"""
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
BUILD = ROOT / "target" / "release"
OUT = ROOT / "release"
DIST = ROOT / "dist"


def version() -> str:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.M)
    return m.group(1) if m else "unknown"


def released(ver: str) -> str | None:
    """The git tag of this version, if it was released (v1.2.0, or v.1.2.0).

    Fetches the tags from GitHub first: a release made on GitHub's Releases page creates its
    tag there only, and a normal `git pull` doesn't bring it down."""
    try:
        subprocess.run(["git", "fetch", "--tags", "--quiet"], cwd=ROOT, capture_output=True,
                       text=True, check=True, timeout=30)
    except (OSError, subprocess.CalledProcessError, subprocess.TimeoutExpired) as e:
        detail = getattr(e, "stderr", None) or e
        print(f"WARNING: couldn't fetch the tags from GitHub ({str(detail).strip()}); "
              "checking the local tags only.")
    try:
        tags = subprocess.run(["git", "tag", "-l"], cwd=ROOT, capture_output=True, text=True,
                              check=True).stdout.split()
    except (OSError, subprocess.CalledProcessError):
        return None
    return next((t for t in (f"v{ver}", f"v.{ver}") if t in tags), None)


def ask(question: str) -> bool:
    return input(f"{question} [y/N] ").strip().lower() in ("y", "yes")


def main() -> int:
    args = sys.argv[1:]
    zip_it = any(a in ("--zip", "-z") for a in args)
    unknown = [a for a in args if a not in ("--zip", "-z")]
    if unknown:
        print(f"Unknown: {' '.join(unknown)}. Use --zip (or -z) to also make the zip.")
        return 1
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

    # A released version's symbols belong to the build that was shipped: keep them.
    keep_symbols = False
    tag = released(ver)
    if tag and (ROOT / "symbols" / ver / "schrink.pdb").exists():
        print(f"WARNING: {ver} is already released (tag {tag}); its saved symbols would be "
              "replaced by this build's.\nBump the version first: python bump_version.py <next>")
        if not ask("Continue without replacing the symbols?"):
            print("Stopped. Nothing was changed.")
            return 1
        keep_symbols = True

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
    if keep_symbols:
        print(f"  symbols/{ver}/schrink.pdb left as it was (the released build's)")
    elif pdb.exists():
        dest = ROOT / "symbols" / ver
        dest.mkdir(parents=True, exist_ok=True)
        shutil.copy2(pdb, dest / pdb.name)
        print(f"  symbols/{ver}/schrink.pdb (keep it, don't ship it)")

    if zip_it:
        DIST.mkdir(exist_ok=True)
        archive = DIST / f"schrink-{ver}-windows-x64.zip"
        replaced = archive.exists()
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
            for f in sorted(OUT.iterdir()):
                if f.is_file():
                    z.write(f, f.name)
        size = archive.stat().st_size / 1e6
        note = " (replaced the old one)" if replaced else ""
        print(f"  dist/{archive.name}, {size:.1f} MB{note}")

    print(f"\nDone: Schrink {ver}. Next: build the installer from installer.iss.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
