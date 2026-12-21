#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Visuals};
use halium::ui::Py2ExeApp;

fn main() -> eframe::Result<()> {
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([720.0, 680.0])
            .with_min_inner_size([550.0, 500.0])
            .with_title("Halium — Автоматическая компиляция Python в EXE")
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        "Halium",
        native_options,
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(Visuals::dark());
            Ok(Box::new(Py2ExeApp::default()))
        }),
    )
}
