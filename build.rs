//! Links the downloaded codec libraries, compiles the small C shims,
//! and copies the DLLs next to the exe.
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const JXL_DLLS: [&str; 6] = [
    "jxl.dll",
    "jxl_threads.dll",
    "jxl_cms.dll",
    "brotlicommon.dll",
    "brotlidec.dll",
    "brotlienc.dll",
];

/// The Visual C++ runtime that the exe and the codec DLLs use. Shipped next to the exe
/// (Microsoft allows this), so Schrink starts on PCs without the Visual C++ Redistributable.
/// msvcp140.dll needs vcruntime140_1.dll (C++ exception handling on x64), even though nothing
/// else imports it.
const VC_DLLS: [&str; 3] = ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll"];

/// The x64 runtime DLLs from the newest Visual Studio redistributable folder.
fn vc_runtime() -> Result<Vec<PathBuf>, String> {
    let program_files = env::var_os("ProgramFiles(x86)").ok_or("ProgramFiles(x86) not set")?;
    let vswhere = Path::new(&program_files).join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    let found = Command::new(&vswhere)
        .args(["-latest", "-products", "*", "-property", "installationPath"])
        .output()
        .map_err(|e| format!("vswhere: {e}"))?;
    let vs = PathBuf::from(String::from_utf8_lossy(&found.stdout).trim());
    let redist = vs.join(r"VC\Redist\MSVC");
    let version = |p: &Path| -> Vec<u32> {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        name.split('.').map(|n| n.parse().unwrap_or(0)).collect()
    };
    let mut versions: Vec<PathBuf> = fs::read_dir(&redist)
        .map_err(|e| format!("{}: {e}", redist.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort_by_key(|p| version(p));
    for dir in versions.iter().rev() {
        let Ok(entries) = fs::read_dir(dir.join("x64")) else {
            continue;
        };
        let crt = entries.flatten().map(|e| e.path()).find(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("Microsoft.VC") && name.ends_with(".CRT")
        });
        if let Some(crt) = crt {
            let dlls: Vec<PathBuf> = VC_DLLS.iter().map(|d| crt.join(d)).collect();
            if dlls.iter().all(|d| d.exists()) {
                return Ok(dlls);
            }
        }
    }
    Err(format!("no x64 runtime under {}", redist.display()))
}

/// assets/splash.png as raw BGRA pixels in OUT_DIR, so the splash shows without decoding
/// anything. Without the PNG, the splash is left out.
fn splash(root: &Path) {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let (mut w, mut h, mut bgra) = (0u32, 0u32, Vec::new());
    if let Ok(file) = fs::File::open(root.join("assets/splash.png")) {
        let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().expect("assets/splash.png: not a PNG");
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader
            .next_frame(&mut buf)
            .expect("assets/splash.png: broken");
        let channels = info.color_type.samples();
        assert!(channels >= 3, "assets/splash.png: must be RGB or RGBA");
        (w, h) = (info.width, info.height);
        bgra = buf[..info.buffer_size()]
            .chunks_exact(channels)
            .flat_map(|p| [p[2], p[1], p[0], 255])
            .collect();
    }
    fs::write(out.join("splash.bgra"), bgra).unwrap();
    fs::write(
        out.join("splash_size.rs"),
        format!(
            "const SPLASH_WIDTH: u32 = {w};
const SPLASH_HEIGHT: u32 = {h};
"
        ),
    )
    .unwrap();
}

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let jxl = root.join("codecs/x64-windows");
    let avif = root.join("codecs/avif");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/logo.ico");
    println!("cargo:rerun-if-changed=assets/splash.png");
    splash(&root);

    // The icon inside the exe, which Explorer, shortcuts and pinned taskbar buttons show.
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/logo.ico");
    // What Task Manager and the file's Properties show.
    resource.set("ProductName", "Schrink");
    resource.set("FileDescription", "Schrink");
    resource
        .compile()
        .expect("could not add the icon to the exe (needs the Windows SDK's rc.exe)");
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
        // Loaded on first use instead of at startup. avif.dll pulls in the AV1 encoders
        // (about 30 MB), so this makes starting faster and idle memory smaller.
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{lib}.dll");
    }
    println!("cargo:rustc-link-lib=delayimp");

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

    println!("cargo::rustc-check-cfg=cfg(has_jpegli)");
    let jpegli = root.join("codecs/jpegli");
    if jpegli.join("jpegli/lib/jpegli/encode.cc").exists() {
        build_jpegli(&jpegli);
        println!("cargo:rustc-cfg=has_jpegli");
    } else {
        println!("cargo:warning=jpegli not found; run fetch_jpegli.py to add it (optional)");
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
    let mut dlls: Vec<PathBuf> = JXL_DLLS.iter().map(|d| jxl.join("bin").join(d)).collect();
    if let Ok(entries) = fs::read_dir(avif.join("bin")) {
        dlls.extend(entries.flatten().map(|e| e.path()));
    }
    // The licenses travel with the exe, so the build folder is a complete release.
    for text in ["LICENSE.txt", "THIRD_PARTY_LICENSES.txt"] {
        println!("cargo:rerun-if-changed={text}");
        dlls.push(root.join(text));
    }
    match vc_runtime() {
        Ok(runtime) => dlls.extend(runtime),
        Err(e) => println!(
            "cargo:warning=Visual C++ runtime DLLs not found ({e}); the exe still runs where the \
             Visual C++ Redistributable is installed"
        ),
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

/// Compiles jpegli and the parts of Highway it needs, from fetch_jpegli.py's download.
/// Uses Visual Studio's clang-cl when present: with MSVC's cl, Highway can only use one
/// fixed set of CPU instructions instead of picking the best at runtime.
fn build_jpegli(root: &Path) {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("jpegli_include");
    fs::create_dir_all(&out).unwrap();
    let turbo = root.join("turbo");
    for header in ["jpeglib.h", "jmorecfg.h"] {
        fs::copy(turbo.join(header), out.join(header)).unwrap();
    }
    // jconfig.h is normally generated by CMake; these are jpegli's settings.
    let template = fs::read_to_string(turbo.join("jconfig.h.in")).unwrap();
    let mut config = String::new();
    for line in template.lines() {
        let line = line
            .replace("@JPEG_LIB_VERSION@", "62")
            .replace("@VERSION@", "3.0.4")
            .replace("@LIBJPEG_TURBO_VERSION_NUMBER@", "3000004")
            .replace("@BITS_IN_JSAMPLE@", "8");
        let line = match line.strip_prefix("#cmakedefine ") {
            Some(rest) => {
                let name = rest.split_whitespace().next().unwrap_or("");
                let on = [
                    "C_ARITH_CODING_SUPPORTED",
                    "D_ARITH_CODING_SUPPORTED",
                    "MEM_SRCDST_SUPPORTED",
                ];
                if on.contains(&name) {
                    format!("#define {rest}")
                } else {
                    format!("/* #undef {name} */")
                }
            }
            None => line,
        };
        config.push_str(&line);
        config.push('\n');
    }
    fs::write(out.join("jconfig.h"), config).unwrap();

    let hwy = [
        "abort",
        "aligned_allocator",
        "per_target",
        "print",
        "targets",
        "timer",
    ];
    let lib = [
        "adaptive_quantization",
        "bit_writer",
        "bitstream",
        "color_quantize",
        "color_transform",
        "common",
        "decode",
        "decode_marker",
        "decode_scan",
        "destination_manager",
        "downsample",
        "encode",
        "encode_finish",
        "encode_streaming",
        "entropy_coding",
        "error",
        "huffman",
        "idct",
        "input",
        "memory_manager",
        "quant",
        "render",
        "simd",
        "source_manager",
        "upsample",
    ];
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .warnings(false)
        .define("HWY_STATIC_DEFINE", None)
        .include(root.join("jpegli"))
        .include(root.join("highway"))
        .include(&out)
        .file("shim/jpegli.cc");
    for f in hwy {
        build.file(root.join(format!("highway/hwy/{f}.cc")));
    }
    for f in lib {
        build.file(root.join(format!("jpegli/lib/jpegli/{f}.cc")));
    }
    let clang = cc::windows_registry::find_tool("x86_64-pc-windows-msvc", "cl.exe")
        .and_then(|cl| {
            // ...\VC\Tools\MSVC\<version>\bin\HostX64\x64\cl.exe -> ...\VC\Tools\Llvm\x64\bin
            let tools = cl.path().ancestors().nth(6)?.to_path_buf();
            Some(tools.join("Llvm/x64/bin/clang-cl.exe"))
        })
        .filter(|p| p.exists());
    match clang {
        Some(path) => {
            build.compiler(path);
        }
        None => {
            println!("cargo:warning=clang-cl not found; jpegli is built with MSVC and runs slower")
        }
    }
    build.compile("jpegli");
}
