// A console program also on Windows, so a shell waits for it and shows its log
// (its manifest keeps Windows 11 24H2+ from opening a console from Explorer).

mod app;
mod config;
mod console;
mod cut;
mod export;
mod ffmpeg;
mod fps;
mod icons;
mod loudness;
mod playback;
mod render;
mod search;
mod source;
mod spectrum;
mod update;
#[cfg(test)]
mod testutil;

use eframe::egui;
use std::path::PathBuf;

const USAGE: &str = "usage: pitchcompare [original] [second track]

Opens the files given (the first is the original, the second is compared
with it). Ctrl+C in the console closes the window.";

fn main() -> eframe::Result {
    console::init();
    let mut files: Vec<PathBuf> = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("-h" | "--help" | "/?") => {
                console::log(USAGE);
                return Ok(());
            }
            Some("-V" | "--version") => {
                console::log(format!("pitchcompare {}", app::VERSION));
                return Ok(());
            }
            // Added by macOS when started from Finder.
            Some(a) if a.starts_with("-psn_") => {}
            Some(a) if a.starts_with('-') && a.len() > 1 => {
                console::log(format!("unknown option: {a}

{USAGE}"));
                std::process::exit(2);
            }
            _ => files.push(PathBuf::from(arg)),
        }
    }
    if files.len() > 2 {
        console::log(format!("too many files

{USAGE}"));
        std::process::exit(2);
    }
    console::log(format!("pitchcompare {} (Ctrl+C to quit)", app::VERSION));
    let cfg = config::Config::load();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(format!("pitchcompare {}", app::VERSION))
        .with_app_id("pitchcompare")
        .with_inner_size([cfg.window_width.max(640.0), cfg.window_height.max(400.0)])
        .with_min_inner_size([640.0, 400.0])
        .with_drag_and_drop(true);
    // On macOS the icon comes from the app bundle (Assets.car / AppIcon.icns).
    // Setting a PNG would replace the adaptive light/dark/clear/tinted Dock
    // icon with a fixed picture, and setting no icon makes eframe use the egui
    // logo, so an empty icon is set, which leaves the bundle's icon alone.
    #[cfg(not(target_os = "macos"))]
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png")) {
        viewport = viewport.with_icon(icon);
    }
    #[cfg(target_os = "macos")]
    {
        viewport = viewport.with_icon(egui::IconData::default());
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let result = eframe::run_native(
        "pitchcompare",
        options,
        Box::new(|cc| Ok(Box::new(app::PitchApp::new(cc, files)))),
    );
    export::wait_detached();
    result
}
