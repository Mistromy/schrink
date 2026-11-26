#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod codec;
mod controls;
mod help;
mod pixels;
mod ui;
mod viewer;
mod worker;

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "imageconvert",
        options,
        Box::new(|cc| Ok(Box::new(ui::App::new(cc)?))),
    )
}
