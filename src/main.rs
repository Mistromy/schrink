#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod codec;
mod config;
mod controls;
mod help;
mod pixels;
mod ui;
mod viewer;
mod worker;

use eframe::{egui, egui_wgpu, wgpu};
use std::time::Instant;

fn main() -> eframe::Result {
    let started = Instant::now();
    let load = config::process_age();
    let stored = config::Stored::load();

    let mut gpu = egui_wgpu::WgpuConfiguration::default();
    // The first run tries every graphics API (Vulkan, DX12, OpenGL) and remembers the one
    // wgpu picked, so later runs start only that one. WGPU_BACKEND still overrides.
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut gpu.wgpu_setup
        && wgpu::Backends::from_env().is_none()
        && let Some(name) = stored.get_str("backend")
    {
        let backends = wgpu::Backends::from_comma_list(name);
        if !backends.is_empty() {
            setup.instance_descriptor.backends = backends;
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_drag_and_drop(true),
        wgpu_options: gpu,
        ..Default::default()
    };
    eframe::run_native(
        "imageconvert",
        options,
        Box::new(move |cc| {
            let startup = config::Startup {
                load,
                window: started.elapsed(),
                first_frame: Default::default(),
            };
            Ok(Box::new(ui::App::new(cc, stored, startup)?))
        }),
    )
}
