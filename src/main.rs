#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod core;
mod font;
mod ocr;
mod render;
mod settings;
mod textlayer;
mod theme;
mod ui_kit;
mod update;
#[cfg(test)]
mod tests;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let open = std::env::args().nth(1).map(std::path::PathBuf::from).filter(|p| p.exists());
    let icon = egui::IconData { rgba: ui_kit::icon_rgba(64), width: 64, height: 64 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("DAKSLE PDF 편집기")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([800.0, 520.0])
            .with_decorations(false)
            .with_resizable(true)
            .with_drag_and_drop(true)
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native("DAKSLE PDF 편집기", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, open)))))
}
