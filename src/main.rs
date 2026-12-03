mod control;
mod hardware;
mod ui;
mod worker;

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("SN6140 Audio Controller")
            .with_app_id("sn6140-ctl")
            .with_inner_size([430.0, 320.0])
            .with_min_inner_size([410.0, 310.0])
            .with_resizable(false),
        ..Default::default()
    };

    eframe::run_native(
        "SN6140 Audio Controller",
        options,
        Box::new(|cc| Ok(Box::new(ui::Sn6140App::new(cc)))),
    )
}
