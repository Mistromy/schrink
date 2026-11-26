"""Writes THIRD_PARTY_LICENSES.txt: the license of every library that ships inside Schrink.

Run it after fetch_avif.py, fetch_jpegli.py and the libjxl download (see the README), and
again whenever dependencies change:

    python collect_licenses.py

Rust crates come from `cargo metadata`: every crate compiled into the Windows exe, with
the license files found in its source. The C libraries' license files come from the codec
downloads; a few files that no package includes (patent grants, MozJPEG's license) are
downloaded from pinned versions into codecs/licenses-extra.
"""
import base64
import hashlib
import json
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent
CODECS = ROOT / "codecs"
EXTRA = CODECS / "licenses-extra"
OUT = ROOT / "THIRD_PARTY_LICENSES.txt"
# Where Schrink's own source code is published (the GPL asks to say so). Fill in once the
# GitHub repository exists, then run this script again.
REPO_URL = "https://github.com/Mistromy/schrink"
TARGET = "x86_64-pc-windows-msvc"

# (file name, URL, served as base64) for files that no downloaded package contains.
PINNED = [
    ("libjxl-PATENTS", "https://raw.githubusercontent.com/libjxl/libjxl/v0.13.0/PATENTS", False),
    ("aom-PATENTS", "https://aomedia.googlesource.com/aom/+/refs/tags/v3.15.3/PATENTS?format=TEXT", True),
    ("svt-av1-PATENTS.md", "https://gitlab.com/AOMediaCodec/SVT-AV1/-/raw/v4.3.0/PATENTS.md", False),
    ("rav1e-PATENTS", "https://raw.githubusercontent.com/xiph/rav1e/v0.8.1/PATENTS", False),
    ("mozjpeg-LICENSE.md", "https://raw.githubusercontent.com/mozilla/mozjpeg/v4.1.5/LICENSE.md", False),
    ("mozjpeg-README.ijg", "https://raw.githubusercontent.com/mozilla/mozjpeg/v4.1.5/README.ijg", False),
]

JXL = CODECS / "x64-windows" / "licenses"
AVIF = CODECS / "avif" / "licenses"
JPEGLI = CODECS / "jpegli" / "licenses"


def crate_dir(name: str) -> Path:
    """Source folder of a crate in the cargo registry (newest version if several)."""
    registry = Path.home() / ".cargo" / "registry" / "src"
    found = sorted(registry.glob(f"*/{name}-[0-9]*"))
    if not found:
        sys.exit(f"crate source not found: {name}")
    return found[-1]


# (name, what it does in Schrink, license, home page, license files)
def c_libraries() -> list:
    webp = crate_dir("libwebp-sys") / "vendor"
    return [
        ("libjxl", "JPEG XL encoding, decoding and JPEG recompression", "BSD-3-Clause",
         "https://github.com/libjxl/libjxl", [JXL / "LICENSE.libjxl", EXTRA / "libjxl-PATENTS"]),
        ("Brotli", "part of libjxl", "MIT", "https://github.com/google/brotli",
         [JXL / "LICENSE.brotli"]),
        ("skcms", "colour management in libjxl", "BSD-3-Clause", "https://skia.org",
         [JXL / "LICENSE.skcms"]),
        ("Highway", "SIMD in libjxl and jpegli", "Apache-2.0 OR BSD-3-Clause",
         "https://github.com/google/highway", [JPEGLI / "highway" / "LICENSE"]),
        ("libavif", "AVIF encoding and decoding", "BSD-2-Clause and others (listed inside)",
         "https://github.com/AOMediaCodec/libavif", [AVIF / "libavif" / "LICENSE"]),
        ("libaom", "AV1 encoder for AVIF", "BSD-2-Clause, AOM Patent License 1.0",
         "https://aomedia.googlesource.com/aom", [AVIF / "aom" / "LICENSE", EXTRA / "aom-PATENTS"]),
        ("SVT-AV1", "AV1 encoder for AVIF", "BSD-3-Clause-Clear, AOM Patent License 1.0",
         "https://gitlab.com/AOMediaCodec/SVT-AV1",
         [AVIF / "svt-av1" / "LICENSE.md", EXTRA / "svt-av1-PATENTS.md"]),
        ("dav1d", "AV1 decoder for AVIF", "BSD-2-Clause", "https://code.videolan.org/videolan/dav1d",
         [AVIF / "libdav1d7" / "COPYING"]),
        ("rav1e", "AV1 encoder, loaded by libavif", "BSD-2-Clause, AOM Patent License 1.0",
         "https://github.com/xiph/rav1e", [AVIF / "rav1e" / "LICENSE", EXTRA / "rav1e-PATENTS"]),
        ("libwebp", "WebP encoding and decoding", "BSD-3-Clause", "https://chromium.googlesource.com/webm/libwebp",
         [webp / "COPYING", webp / "PATENTS"]),
        ("MozJPEG", "JPEG encoding", "IJG AND BSD-3-Clause AND Zlib", "https://github.com/mozilla/mozjpeg",
         [EXTRA / "mozjpeg-LICENSE.md", EXTRA / "mozjpeg-README.ijg"]),
        ("jpegli", "JPEG encoding", "BSD-3-Clause", "https://github.com/google/jpegli",
         [JPEGLI / "jpegli" / "LICENSE", JPEGLI / "jpegli" / "PATENTS"]),
        ("libjpeg-turbo (headers used by jpegli)", "JPEG interface definitions",
         "IJG AND BSD-3-Clause AND Zlib", "https://libjpeg-turbo.org",
         [JPEGLI / "libjpeg-turbo" / "LICENSE.md", JPEGLI / "libjpeg-turbo" / "README.ijg"]),
    ]


MICROSOFT = """\
Microsoft Visual C++ runtime (vcruntime140.dll, msvcp140.dll)
  Redistributed next to the program under the Microsoft Visual Studio license terms
  ("Distributable Code"). Copyright (c) Microsoft Corporation."""


def fetch_pinned() -> None:
    EXTRA.mkdir(parents=True, exist_ok=True)
    for name, url, b64 in PINNED:
        target = EXTRA / name
        if target.exists():
            continue
        print(f"downloading {name}")
        request = urllib.request.Request(url, headers={"User-Agent": "collect-licenses"})
        with urllib.request.urlopen(request, timeout=60) as r:
            data = r.read()
        target.write_bytes(base64.b64decode(data) if b64 else data)


LICENSE_NAMES = ("license", "licence", "copying", "copyright", "notice", "unlicense", "ofl", "ufl")


def license_files(folder: Path) -> list:
    """License-like files at the top of a crate, and one folder down (vendored C code, fonts)."""
    found = []
    for depth in (folder.glob("*"), folder.glob("*/*")):
        for f in sorted(depth):
            name = f.name.lower()
            if f.is_file() and name.startswith(LICENSE_NAMES) and f.suffix.lower() in ("", ".txt", ".md", ".mit", ".apache", ".bsd"):
                if any(p in ("tests", "test", "examples", "benches", "target") for p in f.relative_to(folder).parts):
                    continue
                found.append(f)
    return found


def rust_crates() -> list:
    """(name, version, license expression, folder) of every crate compiled into the exe."""
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--filter-platform", TARGET],
        cwd=ROOT, capture_output=True, check=True).stdout)
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]
    seen, todo = set(), [root]
    while todo:
        node = nodes[todo.pop()]
        for dep in node["deps"]:
            # Normal dependencies only: build tools do not end up in the exe.
            if any(k["kind"] is None for k in dep["dep_kinds"]) and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                todo.append(dep["pkg"])
    crates = []
    for pid in seen:
        p = packages[pid]
        crates.append((p["name"], p["version"], p.get("license") or "see files",
                       Path(p["manifest_path"]).parent))
    return sorted(crates)


def read(f: Path) -> str:
    return f.read_bytes().decode("utf-8", errors="replace").replace("\r\n", "\n").strip()


def main() -> None:
    fetch_pinned()
    rule = "=" * 78
    thin = "-" * 78
    out = [
        "Schrink includes the third-party software listed below. Each is distributed under",
        "its own license, reproduced here. Schrink itself is licensed under the GNU General",
        "Public License, version 3 or later (see LICENSE.txt).",
        f"Source code: {REPO_URL}" if REPO_URL else "Source code: the Schrink repository on GitHub.",
        "",
        rule, "PART 1: C and C++ LIBRARIES", rule, "",
    ]
    missing = []
    for name, used, license, home, files in c_libraries():
        out += [thin, f"{name}  ({used})", f"License: {license}", home, thin, ""]
        for f in files:
            if not f.exists():
                missing.append(str(f))
                continue
            out += [read(f), ""]
    out += [thin, MICROSOFT, thin, ""]

    crates = rust_crates()
    out += [rule, "PART 2: RUST CRATES", rule, "",
            "Crates with identical license texts are grouped together.", ""]
    groups: dict = {}
    without = []
    for name, version, license, folder in crates:
        files = license_files(folder)
        if not files:
            without.append((name, version, license))
            continue
        texts = "\n\n".join(read(f) for f in files)
        key = hashlib.sha256(texts.encode()).hexdigest()
        groups.setdefault(key, ([], texts))[0].append(f"{name} {version} ({license})")
    for names, texts in sorted(groups.values(), key=lambda g: g[0][0].lower()):
        out += [thin] + [f"  {n}" for n in names] + [thin, "", texts, ""]
    if without:
        out += [thin, "These crates include no license file. Schrink uses them under the license",
                "named after each; its full text is above (for example with the wgpu crates).", thin]
        for n, v, l in without:
            if "Apache-2.0" in l:
                use = "Apache-2.0"
            elif l == "BSL-1.0":
                use = "BSL-1.0, which needs no notice in compiled programs"
            else:
                use = l
            out.append(f"  {n} {v} ({l}): used under {use}")
        out.append("")

    if missing:
        sys.exit("Missing license files (run the fetch scripts first):\n  " + "\n  ".join(missing))
    OUT.write_text("\n".join(out), encoding="utf-8", newline="\n")
    print(f"{OUT.name}: {len(crates)} Rust crates in {len(groups)} groups, "
          f"{len(without)} without a license file, {len(c_libraries())} C libraries")
    for n, v, l in without:
        print(f"  no license file: {n} {v} ({l})")


if __name__ == "__main__":
    main()
