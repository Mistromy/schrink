"""Downloads the jpegli source (and the Highway SIMD library it uses) into codecs/jpegli,
with their license files in codecs/jpegli/licenses. Cargo then compiles it with the rest
of the app. Files that did not change are left alone, so running this again does not cause
a rebuild. Standard library only.

    python fetch_jpegli.py

Pinned commits: jpegli main as of 2026-11-18, and the Highway and libjpeg-turbo versions
that commit uses. GitHub serves exactly these commits.
"""
import io
import shutil
import sys
import urllib.request
import zipfile
from pathlib import Path

OUT = Path(__file__).resolve().parent / "codecs" / "jpegli"
SOURCES = [
    # (repository, commit, folder inside the archive to keep, destination)
    ("google/jpegli", "c7d342c25d3587ac0110c915989ad94f414b6c8d", "lib/", "jpegli/lib"),
    ("google/highway", "271a9a0ed9de1232d9117f1572c3fe28f8542ec1", "hwy/", "highway/hwy"),
    ("libjpeg-turbo/libjpeg-turbo", "8ecba3647edb6dd940463fedf38ca33a8e2a73d1", "", "turbo"),
]
# Only these files are needed from libjpeg-turbo: the public header and config template.
TURBO_FILES = {"jpeglib.h", "jmorecfg.h", "jconfig.h.in"}
# License and patent files at the top of each repository.
LICENSE_FILES = {"LICENSE", "LICENSE-BSD3", "PATENTS", "LICENSE.md", "README.ijg"}


def write(target: Path, data: bytes) -> None:
    if target.exists() and target.read_bytes() == data:
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(data)


def fetch(repo: str, commit: str) -> bytes:
    url = f"https://codeload.github.com/{repo}/zip/{commit}"
    print(f"downloading {repo} @ {commit[:12]}")
    request = urllib.request.Request(url, headers={"User-Agent": "fetch-jpegli"})
    with urllib.request.urlopen(request, timeout=300) as r:
        return r.read()


def main() -> None:
    for repo, commit, keep, dest in SOURCES:
        with zipfile.ZipFile(io.BytesIO(fetch(repo, commit))) as z:
            for name in z.namelist():
                if name.endswith("/"):
                    continue
                inner = name.split("/", 1)[1]  # drop "repo-commit/"
                if inner in LICENSE_FILES:
                    write(OUT / "licenses" / repo.split("/")[1] / inner, z.read(name))
                    continue
                if repo.startswith("libjpeg-turbo"):
                    if inner not in TURBO_FILES:
                        continue
                    target = OUT / dest / inner
                elif inner.startswith(keep):
                    target = OUT / dest / inner[len(keep):]
                else:
                    continue
                write(target, z.read(name))
    needed = [OUT / "jpegli/lib/jpegli/encode.cc", OUT / "highway/hwy/targets.cc",
              OUT / "turbo/jpeglib.h", OUT / "turbo/jconfig.h.in"]
    missing = [str(p) for p in needed if not p.exists()]
    if missing:
        sys.exit(f"Unexpected archive layout, missing: {missing}")
    print(f"Done: {OUT}")


if __name__ == "__main__":
    main()
