#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use std::sync::Arc;

fn load_icon() -> Arc<egui::IconData> {
    let bytes = include_bytes!("../assets/icon.ico");
    let image = image::load_from_memory(bytes).expect("Failed to load icon");
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    Arc::new(egui::IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ELY Video Player")
            .with_app_id("ely.video.player")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([880.0, 560.0])
            .with_icon(load_icon()),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "ELY Video Player",
        options,
        Box::new(|cc| Ok(Box::new(ely_video_player::app::ElyApp::new(cc)))),
    )
}
