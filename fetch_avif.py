"""Downloads the prebuilt AVIF libraries (libavif, SVT-AV1, libaom, dav1d, rav1e)
from conda-forge into codecs/avif, with their license files in codecs/avif/licenses.
Only Python's standard library plus `zstandard`.

    python -m pip install zstandard
    python fetch_avif.py
"""
import hashlib
import io
import shutil
import sys
import tarfile
import urllib.request
import zipfile
from pathlib import Path

try:
    import zstandard
except ImportError:
    sys.exit("Missing module: run  python -m pip install zstandard  first.")

BASE = "https://conda.anaconda.org/conda-forge/win-64/"
# Exact builds, checked against these SHA-256 hashes.
PACKAGES = [
    ("libavif16-1.4.2-h2664428_7.conda", "e2d261788530447a63445f47639f8316ecde0b4aa5ba6c0bf3ee66c9cc14cf88"),
    ("libavif-1.4.2-hf3353cb_7.conda", "cc1fe1226c9d9743d30a900c5967db52303609c0b32066bfa619be7508313c9a"),
    ("aom-3.15.3-pl5321h06fc181_0.conda", "302f726d93ad4c113a8f7b8d72b5d1bcf1ad3ff10950ee6161b99787025458da"),
    ("svt-av1-4.3.0-hac47afa_0.conda", "a5575c389ee81a33401dbc359087a8a527adc11225488d2a8b811a1cfe0869a1"),
    ("libdav1d7-1.5.5-h7a3f0e1_0.conda", "51e0bb208b7a2209b74e3169eb28fd3c2ccc7748f9c8e636769f0e509180f23f"),
    ("rav1e-0.8.1-h5012fac_2.conda", "4f8f85b0798fdceb872a43176687b6dcdc64da2645e4ec1888e236f010d791ca"),
]

OUT = Path(__file__).resolve().parent / "codecs" / "avif"


def fetch(name: str, sha256: str) -> bytes:
    print(f"downloading {name}")
    request = urllib.request.Request(BASE + name, headers={"User-Agent": "fetch-avif"})
    with urllib.request.urlopen(request, timeout=120) as r:
        data = r.read()
    if hashlib.sha256(data).hexdigest() != sha256:
        sys.exit(f"{name}: checksum mismatch, stopping.")
    return data


def untar(z: zipfile.ZipFile, prefix: str) -> tarfile.TarFile:
    inner = next(n for n in z.namelist() if n.startswith(prefix) and n.endswith(".tar.zst"))
    data = zstandard.ZstdDecompressor().stream_reader(io.BytesIO(z.read(inner))).read()
    return tarfile.open(fileobj=io.BytesIO(data))


def extract(conda: bytes, package: str) -> None:
    """A .conda file is a zip holding pkg-*.tar.zst (the files) and info-*.tar.zst
    (metadata, including the license texts). Copies DLLs, libs, headers and licenses."""
    with zipfile.ZipFile(io.BytesIO(conda)) as z:
        info = untar(z, "info-")
        files = untar(z, "pkg-")
    with info:
        for m in info.getmembers():
            path = Path(m.name)
            if m.isfile() and path.parts[:2] == ("info", "licenses"):
                target = OUT / "licenses" / package / Path(*path.parts[2:])
                target.parent.mkdir(parents=True, exist_ok=True)
                with info.extractfile(m) as src, open(target, "wb") as dst:
                    shutil.copyfileobj(src, dst)
    with files as tar:
        for m in tar.getmembers():
            if not m.isfile():
                continue
            path = Path(m.name)
            parts = path.parts
            if len(parts) < 3 or parts[0] != "Library":
                continue
            if parts[1] == "bin" and path.suffix.lower() == ".dll":
                target = OUT / "bin" / path.name
            elif parts[1] == "lib" and path.suffix.lower() == ".lib":
                target = OUT / "lib" / path.name
            elif parts[1] == "include" and len(parts) >= 3 and parts[2] == "avif":
                target = OUT / "include" / Path(*parts[2:])
            else:
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            with tar.extractfile(m) as src, open(target, "wb") as dst:
                shutil.copyfileobj(src, dst)


def main() -> None:
    if OUT.exists():
        shutil.rmtree(OUT)
    for name, sha in PACKAGES:
        # "libavif16-1.4.2-h2664428_7.conda" -> "libavif16"
        package = name.rsplit("-", 2)[0]
        extract(fetch(name, sha), package)
    print("\nDone. Files:")
    for f in sorted(OUT.rglob("*")):
        if f.is_file():
            print("  ", f.relative_to(OUT.parent.parent))
    if not (OUT / "lib" / "avif.lib").exists() or not (OUT / "include" / "avif" / "avif.h").exists():
        sys.exit("avif.lib or avif.h is missing from the packages; please report this.")


if __name__ == "__main__":
    main()
