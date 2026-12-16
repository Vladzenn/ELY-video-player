#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ELY Video Player")
            .with_app_id("ely.video.player")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([880.0, 560.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "ELY Video Player",
        options,
        Box::new(|cc| Ok(Box::new(ely_video_player::app::ElyApp::new(cc)))),
    )
}
