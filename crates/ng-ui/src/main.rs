//! NutriGlass: the egui desktop workspace for the ESP32-S3 jaw-sensor camera.

mod app;
mod image_cache;
mod jobs;
mod panels;
mod results;
mod snapshot;
mod ui;
mod widgets;

use app::NutriGlassApp;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("NutriGlass")
            .with_app_id("nutriglass")
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([1040.0, 680.0]),
        ..Default::default()
    };
    eframe::run_native(
        "NutriGlass",
        options,
        Box::new(|cc| Ok(Box::new(NutriGlassApp::new(cc)))),
    )
}
