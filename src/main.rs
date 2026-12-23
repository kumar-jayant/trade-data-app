#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

use trade_data_app::ui::App;

fn main() -> eframe::Result<()> {
    trade_data_app::logging::init();
    // TDA_WIN=WxH: window size override, used for screenshots in tests
    let size = std::env::var("TDA_WIN")
        .ok()
        .and_then(|v| v.split_once('x').map(|(w, h)| (w.parse().unwrap_or(1380.0), h.parse().unwrap_or(860.0))))
        .unwrap_or((1380.0_f32, 860.0_f32));
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([size.0, size.1])
            .with_min_inner_size([980.0, 600.0])
            .with_title(concat!("Trade Data ", env!("CARGO_PKG_VERSION"))),
        ..Default::default()
    };
    eframe::run_native("Trade Data", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
