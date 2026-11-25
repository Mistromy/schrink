//! Links the downloaded libjxl DLLs and copies them next to the exe.
use std::{env, fs, path::Path};

const DLLS: [&str; 6] = [
    "jxl.dll",
    "jxl_threads.dll",
    "jxl_cms.dll",
    "brotlicommon.dll",
    "brotlidec.dll",
    "brotlienc.dll",
];
const LIBS: [&str; 3] = ["jxl", "jxl_threads", "jxl_cms"];

fn main() {
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("codecs/x64-windows");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", root.display());

    let mut missing = Vec::new();
    for dll in DLLS {
        missing.push(root.join("bin").join(dll));
    }
    for lib in LIBS {
        missing.push(root.join("lib").join(format!("{lib}.lib")));
    }
    missing.retain(|p| !p.exists());
    if !missing.is_empty() {
        panic!("libjxl is missing, see SETUP.md. Not found: {missing:#?}");
    }

    println!(
        "cargo:rustc-link-search=native={}",
        root.join("lib").display()
    );
    for lib in LIBS {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }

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
    for dll in DLLS {
        if let Err(e) = fs::copy(root.join("bin").join(dll), exe_dir.join(dll)) {
            println!("cargo:warning=could not copy {dll}: {e}");
        }
    }
}
