#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod codec;
mod controls;
mod help;
mod pixels;
mod ui;
mod viewer;
mod worker;

use eframe::{egui, egui_wgpu, wgpu};

fn main() -> eframe::Result {
    let mut gpu = egui_wgpu::WgpuConfiguration::default();
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut gpu.wgpu_setup {
        // By default every graphics API is tried (Vulkan, DX12, OpenGL), which loads all
        // their drivers. DX12 alone starts faster and uses less memory. WGPU_BACKEND overrides.
        if wgpu::Backends::from_env().is_none() {
            setup.instance_descriptor.backends = wgpu::Backends::DX12;
        }
        // The viewer is light work: no need to wake a second, power-hungry GPU.
        if wgpu::PowerPreference::from_env().is_none() {
            setup.power_preference = wgpu::PowerPreference::LowPower;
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
        Box::new(|cc| Ok(Box::new(ui::App::new(cc)?))),
    )
}
