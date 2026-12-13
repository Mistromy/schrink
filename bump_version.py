"""Sets Schrink's version everywhere it is written by hand.

    python bump_version.py 1.3.0

- Cargo.toml: the `version = "..."` line under [package] (not the libraries' versions).
  Cargo.lock follows on the next build; crash reports and make_release.py read it from here.
- installer.iss: `#define MyAppVersion "..."`.
- changelog/<version>.md: created with an "Unreleased" heading if it doesn't exist yet.

Checks both files before writing either, so a bump is never half done. Only edits files:
nothing is committed, tagged or pushed.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
CARGO = ROOT / "Cargo.toml"
INSTALLER = ROOT / "installer.iss"
CHANGELOG = ROOT / "changelog"

VERSION = re.compile(r"^\d+\.\d+\.\d+$")
# The [package] section: from its header to the next section header.
PACKAGE = re.compile(r"^\[package\][^\n]*\n(?:(?!\[).*\n?)*", re.M)
CARGO_LINE = re.compile(r'^(version\s*=\s*")([^"]+)(")', re.M)
INSTALLER_LINE = re.compile(r'^(#define MyAppVersion ")([^"]+)(")', re.M)


def read(path: Path) -> str:
    # newline="" keeps the file's own line endings when it is written back.
    with open(path, encoding="utf-8", newline="") as f:
        return f.read()


def write(path: Path, text: str) -> None:
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(text)


def numbers(version: str) -> tuple[int, ...]:
    return tuple(int(n) for n in version.split("."))


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 1
    new = sys.argv[1].strip()
    if not VERSION.match(new):
        print(f'"{new}" is not a version like 1.3.0 (three numbers, no "v").')
        return 1

    cargo = read(CARGO)
    package = PACKAGE.search(cargo)
    if not package:
        print("Cargo.toml: no [package] section found. Nothing changed.")
        return 1
    found = CARGO_LINE.findall(package.group(0))
    if len(found) != 1:
        print(f"Cargo.toml: expected one version line under [package], found {len(found)}. "
              "Nothing changed.")
        return 1
    old = found[0][1]

    installer = read(INSTALLER)
    found = INSTALLER_LINE.findall(installer)
    if len(found) != 1:
        print(f"installer.iss: expected one MyAppVersion line, found {len(found)}. "
              "Nothing changed.")
        return 1
    old_installer = found[0][1]

    if numbers(new) <= numbers(old):
        print(f"{new} is not higher than the current version {old}. Nothing changed.")
        return 1

    start, end = package.span()
    section = CARGO_LINE.sub(lambda m: m.group(1) + new + m.group(3), package.group(0))
    write(CARGO, cargo[:start] + section + cargo[end:])
    write(INSTALLER, INSTALLER_LINE.sub(lambda m: m.group(1) + new + m.group(3), installer))
    print(f"Cargo.toml     {old} -> {new}")
    print(f"installer.iss  {old_installer} -> {new}")

    notes = CHANGELOG / f"{new}.md"
    if notes.exists():
        print(f"changelog/{new}.md already exists, left as it is.")
    else:
        CHANGELOG.mkdir(exist_ok=True)
        write(notes, f"# Changelog\n\n## [{new}] - Unreleased\n")
        print(f"changelog/{new}.md created.")
    print("Cargo.lock updates on the next build. Nothing was committed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
