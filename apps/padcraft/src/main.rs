//! The PadCraft desktop app.
#![windows_subsystem = "windows"]

use padcraft_core::config::Config;

const APP_ID: &str = "io.github.jlrosssc.padcraft";

fn main() -> eframe::Result {
    let icon = image::load_from_memory(include_bytes!("../../../assets/app-icon/hicolor/256x256/apps/io.github.jlrosssc.padcraft.png"))
        .map(|i| i.to_rgba8())
        .ok();
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_app_id(APP_ID)
        .with_title("PadCraft")
        .with_inner_size([1100.0, 720.0])
        .with_min_inner_size([760.0, 480.0]);
    if let Some(i) = icon {
        let (width, height) = i.dimensions();
        viewport = viewport.with_icon(eframe::egui::IconData {
            rgba: i.into_raw(),
            width,
            height,
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "PadCraft",
        options,
        Box::new(|cc| Ok(Box::new(padcraft_ui_egui::PadCraft::new(&cc.egui_ctx, Config::load())))),
    )
}
