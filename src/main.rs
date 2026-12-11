#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod model;
mod parser;
mod theme;
mod ui;

use std::path::PathBuf;

use app::Startup;

fn main() -> eframe::Result {
    let startup = parse_args();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 700.0])
            .with_min_inner_size([900.0, 560.0])
            .with_title("JSON Arbor")
            .with_icon(app_icon()),
        #[cfg(target_os = "macos")]
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            // One frame in flight lets Metal use two drawables.
            desired_maximum_frame_latency: Some(1),
            ..Default::default()
        },
        ..Default::default()
    };
    eframe::run_native(
        "JSON Arbor",
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            let mut cjk_loaded = false;
            let cjk_ok = theme::ensure_cjk(&cc.egui_ctx, &mut cjk_loaded);
            theme::Theme::dark().apply(&cc.egui_ctx);
            let mut app = app::ArborApp::new(startup);
            app.set_font_state(cjk_ok);
            Ok(Box::new(app))
        }),
    )
}

fn app_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("embedded app icon")
}

fn parse_args() -> Startup {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        None => Startup::None,
        Some(flag) if flag == "--demo" => {
            let n = args
                .next()
                .and_then(|s| s.to_str().and_then(|t| t.parse::<u32>().ok()))
                .unwrap_or(200_000)
                .min(2_000_000);
            Startup::Demo(n)
        }
        Some(flag) if flag == "--help" || flag == "-h" => {
            eprintln!(
                "JSON Arbor\n\n  json-arbor [file.json]\n  json-arbor --demo [count]\n\n在树里折叠、搜索和编辑大型 JSON / JSONL。"
            );
            std::process::exit(0);
        }
        Some(path) => Startup::Open(PathBuf::from(path)),
    }
}
