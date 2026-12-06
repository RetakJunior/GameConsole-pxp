mod app;
mod integrations;
mod logo;
mod model;
mod process_monitor;
mod storage;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([760.0, 520.0])
            .with_icon(logo::icon_data())
            .with_title("GameConsole"),
        ..Default::default()
    };

    eframe::run_native(
        "GameConsole",
        options,
        Box::new(|cc| Ok(Box::new(app::GameConsoleApp::new(cc)))),
    )
}
