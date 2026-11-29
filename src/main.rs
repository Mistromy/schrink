#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod codec;
mod config;
mod controls;
mod crash;
mod gpu_test;
mod help;
mod pixels;
mod splash;
mod ui;
mod viewer;
mod worker;

use eframe::{egui, egui_wgpu, wgpu};
use std::time::Instant;

fn main() -> eframe::Result {
    // A copy of Schrink started only to test one graphics API, see gpu_test.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some(gpu_test::CHILD_FLAG) {
        gpu_test::child(args.get(2).map_or("", String::as_str));
        return Ok(());
    }
    crash::install();
    // First, so it appears while everything else starts. Not when capturing its picture.
    let capture = std::env::var_os("SCHRINK_CAPTURE_SPLASH").map(std::path::PathBuf::from);
    let position = if capture.is_none() {
        splash::show()
    } else {
        None
    };
    // Set SCHRINK_CRASH_TEST to "panic" or "native" to check the crash report on a PC.
    match std::env::var("SCHRINK_CRASH_TEST").as_deref() {
        Ok("panic") => panic!("crash test requested"),
        // SAFETY: deliberately not safe: writes to address 0 to cause a real crash.
        Ok("native") => unsafe { std::ptr::null_mut::<u8>().write_volatile(1) },
        _ => {}
    }
    let started = Instant::now();
    let load = config::process_age();
    let mut stored = config::Stored::load();
    config::prioritise_this_thread();

    let mut gpu = egui_wgpu::WgpuConfiguration::default();
    // WGPU_BACKEND still overrides.
    let backend = choose_backend(&mut stored);
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut gpu.wgpu_setup
        && wgpu::Backends::from_env().is_none()
    {
        setup.instance_descriptor.backends = backend;
    }
    // Queue one frame instead of egui's default two, so what is dragged stays one frame
    // closer to the mouse.
    gpu.surface = egui_wgpu::SurfaceConfig::LOW_LATENCY;
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(splash::WINDOW)
        .with_drag_and_drop(true);
    if let Some(p) = position {
        viewport = viewport.with_position(p);
    }
    // The title bar and Alt+Tab icon; the largest size in the .ico.
    let icon = include_bytes!("../assets/logo.ico");
    if let Ok(image) = image::load_from_memory_with_format(icon, image::ImageFormat::Ico) {
        let rgba = image.to_rgba8();
        viewport = viewport.with_icon(egui::IconData {
            width: rgba.width(),
            height: rgba.height(),
            rgba: rgba.into_raw(),
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        wgpu_options: gpu,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Schrink",
        options,
        Box::new(move |cc| {
            let startup = config::Startup {
                load,
                window: started.elapsed(),
                first_frame: Default::default(),
            };
            Ok(Box::new(ui::App::new(cc, stored, startup, capture)?))
        }),
    );
    splash::close();
    if let Err(e) = &result {
        // "starting" stays set, so the next start tries another graphics API.
        crash::startup_failed(e);
    }
    result
}

/// The graphics API to start with: the fastest one the background test found to work, or
/// DX12, which is the most dependable on Windows. If the last start never drew its first
/// frame (a crash in the graphics driver, for example), the other of DX12 and OpenGL.
fn choose_backend(stored: &mut config::Stored) -> wgpu::Backends {
    let saved = stored
        .get_str("backend")
        .map(wgpu::Backends::from_comma_list);
    // DX12, with OpenGL as a fallback in the same start for PCs without DX12 (older GPUs).
    let default = wgpu::Backends::DX12 | wgpu::Backends::GL;
    let mut backend = saved.filter(|b| !b.is_empty()).unwrap_or(default);
    if stored.get::<bool>("starting").unwrap_or(false) {
        let (next, name) = if backend.contains(wgpu::Backends::DX12) {
            (wgpu::Backends::GL, "gl")
        } else {
            (default, "dx12,gl")
        };
        backend = next;
        stored.set("backend", name);
        // Tests the APIs again in the background once this start works, so a start that
        // was only interrupted (closed before it drew) does not keep the fallback for good.
        stored.remove("gpu_results");
    }
    // Cleared once the first frame is drawn.
    stored.set("starting", true);
    backend
}

