# Schrink - VibeSlop Image Compression
Simple, fast rust program to compress photos into common formats with a preview
![Main Ui screenshot](assets/images/screenshot_mainUI.webp)[^1]

# Features:

- instant loading
- Image comparison and viewer  
- before & after slider and Difference blending mode
- jpeg -> jxl recompression
- preview for large images
- compress to specific size / quality
- image resize
- make image savable in discord gif picker (webp only)
- color palette control for png & gif compression
- copy/paste support
- Explorer Context Menu buttons

Supported output formats:
- avif
- webp
- jpeg xl
- jpeg
- png
- gif

# Download:

Windows 10 and 11, 64-bit.  
Download and run installer from [latest release](https://github.com/Mistromy/schrink/releases/latest)  
OR  
Download download zip from [latest release](https://github.com/Mistromy/schrink/releases/latest), unpack and run schrink.exe

Windows may warn that the app is unrecognised, because it is not code-signed: choose
"More info", then "Run anyway".

# Compile:

Everything below runs in PowerShell, in the folder you cloned Schrink into.

## 1. Tools

- **Rust** 1.95 or newer: https://rustup.rs
- **Visual Studio 2022** (Community or Build Tools) with the "Desktop development with C++"
  workload. Optional: its "C++ Clang tools for Windows" component, which makes jpegli faster.
- **Python 3**, for the download scripts.
- **NASM** (recommended), for MozJPEG's fast code paths. Without it JPEG still works, slower:

```powershell
winget install NASM.NASM
```

## 2. Codec libraries

**libjxl** (JPEG XL), the official release:

```powershell
Invoke-WebRequest https://github.com/libjxl/libjxl/releases/download/v0.13.0/jxl-x64-windows.zip -OutFile "$env:TEMP\jxl-x64-windows.zip"
```

```powershell
(Get-FileHash "$env:TEMP\jxl-x64-windows.zip").Hash -eq "61f382a964f4669095cd460f0b588ed8fb55500b33f7a16bc03c6ef7dce689d9"
```

This must print `True`. Then:

```powershell
Expand-Archive "$env:TEMP\jxl-x64-windows.zip" -DestinationPath codecs
```

**AVIF** (libavif, SVT-AV1, libaom, dav1d), prebuilt from conda-forge, each download checked
against a fixed SHA-256 hash:

```powershell
python -m pip install zstandard
```

```powershell
python fetch_avif.py
```

**jpegli** (optional, recommended), compiled together with the app. Without it, jpegli is
greyed out:

```powershell
python fetch_jpegli.py
```

WebP, MozJPEG and the PNG optimiser are compiled from source by Cargo; nothing to download.

## 3. Build

```powershell
cargo build --release
```

The first build takes a few minutes. `target\release` then holds the whole app: `schrink.exe`,
its DLLs (including the Visual C++ runtime, copied from Visual Studio) and the license files.
Copy that folder anywhere to run it elsewhere.

Tests encode a small image in every format:

```powershell
cargo test --release
```

## 4. Licenses

`THIRD_PARTY_LICENSES.txt` lists every library inside Schrink with its license. After changing
dependencies or codec versions, regenerate it:

```powershell
python collect_licenses.py
```

## If it fails

| Message | Cause |
|---|---|
| `Codec files are missing` | step 2 not done, or `codecs\x64-windows` / `codecs\avif` in the wrong place |
| `LNK2019` mentioning `Jxl` or `avif` | a `.lib` is missing or from another version |
| `... .dll was not found` on start | a DLL is not next to the exe |
| `NASM not installed` warning | NASM missing; the build still works |
| `could not add the icon to the exe` | the Windows SDK is missing from Visual Studio |

# Screenshots:
Compare 2 Compression types:
![Compare compresison mode](assets/images/screenshot_compare.jxl)  
View Difference:
![Difference view](assets/images/screenshot_difference.webp)

# Note:
Schrink's development heavily leaned on the use of AI, but the tool was made for anyone who needs to make file smaller while retaining control over quality, artists who need to make huge files smaller, photographers, archivers, etc. This is a passion project made to fill in the gap between the features offered by codecs and such, and the features used by gui tools as well as how simple they are to use.

# Credits:

Schrink is built on these projects:
[libjxl](https://github.com/libjxl/libjxl),
[libavif](https://github.com/AOMediaCodec/libavif),
[SVT-AV1](https://gitlab.com/AOMediaCodec/SVT-AV1),
[libaom](https://aomedia.googlesource.com/aom),
[dav1d](https://code.videolan.org/videolan/dav1d),
[libwebp](https://chromium.googlesource.com/webm/libwebp),
[MozJPEG](https://github.com/mozilla/mozjpeg),
[jpegli](https://github.com/google/jpegli),
[oxipng](https://github.com/shssoichiro/oxipng),
[libimagequant](https://github.com/ImageOptim/libimagequant),
[SSIMULACRA2](https://github.com/cloudinary/ssimulacra2) (via fast-ssim2),
[egui](https://github.com/emilk/egui) and [wgpu](https://github.com/gfx-rs/wgpu).
Inspired by [Squoosh](https://squoosh.app).

# License:

GPL-3.0-or-later, see [LICENSE.txt](LICENSE.txt). The libraries inside Schrink keep their own
licenses, listed in [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt).

# Footnotes:
[^1]: btw that picture was made by me in blender
