//! Links the downloaded codec libraries, compiles the small C shims,
//! and copies the DLLs next to the exe.
use std::{
    env, fs,
    path::{Path, PathBuf},
};

const JXL_DLLS: [&str; 6] = [
    "jxl.dll",
    "jxl_threads.dll",
    "jxl_cms.dll",
    "brotlicommon.dll",
    "brotlidec.dll",
    "brotlienc.dll",
];

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let jxl = root.join("codecs/x64-windows");
    let avif = root.join("codecs/avif");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=shim");
    println!("cargo:rerun-if-changed=codecs");

    // libjxl: official release zip.
    let mut missing: Vec<PathBuf> = JXL_DLLS.iter().map(|d| jxl.join("bin").join(d)).collect();
    for lib in ["jxl", "jxl_threads", "jxl_cms"] {
        missing.push(jxl.join("lib").join(format!("{lib}.lib")));
    }
    // libavif and its encoders: fetch_avif.py.
    missing.push(avif.join("lib/avif.lib"));
    missing.push(avif.join("include/avif/avif.h"));
    missing.retain(|p| !p.exists());
    if !missing.is_empty() {
        panic!("Codec files are missing, see SETUP.md. Not found: {missing:#?}");
    }

    for dir in [jxl.join("lib"), avif.join("lib")] {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    for lib in ["jxl", "jxl_threads", "jxl_cms", "avif"] {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }

    // JPEG shim against MozJPEG, which the mozjpeg-sys crate builds.
    let mut jpeg = cc::Build::new();
    jpeg.file("shim/jpeg.c");
    let includes = env::var_os("DEP_JPEG_INCLUDE").expect("mozjpeg-sys did not report its headers");
    for dir in env::split_paths(&includes) {
        jpeg.include(dir);
    }
    jpeg.compile("shim_jpeg");

    cc::Build::new()
        .file("shim/avif.c")
        .include(avif.join("include"))
        .compile("shim_avif");

    // OUT_DIR sits somewhere below target/<profile>.
    let out = env::var("OUT_DIR").unwrap();
    let profile = env::var("PROFILE").unwrap();
    let Some(exe_dir) = Path::new(&out)
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == profile.as_str()))
    else {
        println!("cargo:warning=copy the codec DLLs next to the exe by hand");
        return;
    };
    let mut dlls: Vec<PathBuf> = JXL_DLLS.iter().map(|d| jxl.join("bin").join(d)).collect();
    if let Ok(entries) = fs::read_dir(avif.join("bin")) {
        dlls.extend(entries.flatten().map(|e| e.path()));
    }
    for dll in dlls {
        let Some(name) = dll.file_name() else {
            continue;
        };
        if let Err(e) = fs::copy(&dll, exe_dir.join(name)) {
            println!("cargo:warning=could not copy {}: {e}", dll.display());
        }
    }
}
