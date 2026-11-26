#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod codec;
mod config;
mod controls;
mod crash;
mod gpu_test;
mod help;
mod pixels;
mod ui;
mod viewer;
mod worker;

use eframe::{egui, egui_wgpu, wgpu};
use std::time::Instant;

fn main() -> eframe::Result {
    crash::install();
    // Set SCHRINK_CRASH_TEST to "panic" or "native" to check the crash report on a PC.
    match std::env::var("SCHRINK_CRASH_TEST").as_deref() {
        Ok("panic") => panic!("crash test requested"),
        // SAFETY: deliberately not safe: writes to address 0 to cause a real crash.
        Ok("native") => unsafe { std::ptr::null_mut::<u8>().write_volatile(1) },
        _ => {}
    }
    let started = Instant::now();
    let load = config::process_age();
    let stored = config::Stored::load();
    config::prioritise_this_thread();

    let mut gpu = egui_wgpu::WgpuConfiguration::default();
    // The first run starts with wgpu's own choice and tests Vulkan, DX12 and OpenGL in the
    // background; later runs start only the fastest. WGPU_BACKEND still overrides.
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut gpu.wgpu_setup
        && wgpu::Backends::from_env().is_none()
        && let Some(name) = stored.get_str("backend")
    {
        let backends = wgpu::Backends::from_comma_list(name);
        if !backends.is_empty() {
            setup.instance_descriptor.backends = backends;
        }
    }
    // Queue one frame instead of egui's default two, so what is dragged stays one frame
    // closer to the mouse.
    gpu.surface = egui_wgpu::SurfaceConfig::LOW_LATENCY;
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 800.0])
        .with_drag_and_drop(true);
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
            Ok(Box::new(ui::App::new(cc, stored, startup)?))
        }),
    );
    if let Err(e) = &result {
        // The saved graphics API may no longer work (new GPU or driver): start fresh next time.
        let mut stored = config::Stored::load();
        stored.remove("backend");
        stored.remove("gpu_results");
        crash::startup_failed(e);
    }
    result
}
