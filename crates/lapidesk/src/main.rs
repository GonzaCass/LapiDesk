#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod capture;
mod clipboard;
mod config;
mod elevate;
mod files;
mod host;
mod input;
mod keyhook;
mod theme;
mod tray;
mod ui;
mod updater;
mod viewer;

use std::sync::Arc;
use tracing_subscriber::EnvFilter;
use ui::LapiDeskApp;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn load_viewport_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    updater::cleanup_old_binary();

    // Handle Windows Service & elevation CLI actions before opening GUI
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--service") {
        elevate::run_as_windows_service();
        std::process::exit(0);
    }
    if args.iter().any(|a| a == "--host-daemon") {
        host::run_headless_daemon();
        std::process::exit(0);
    }
    if args.iter().any(|a| a == "--install-service") {
        let _ = elevate::install_windows_service(None);
        std::process::exit(0);
    }
    if args.iter().any(|a| a == "--uninstall-service") {
        let _ = elevate::uninstall_windows_service();
        std::process::exit(0);
    }
    if args.get(1).map(|s| s.as_str()) == Some("status") && args.iter().any(|a| a == "--json") {
        let cfg = config::AppConfig::load();
        let monitors = capture::enumerate_monitors();
        let out = serde_json::json!({
            "host_code": cfg.host_code,
            "relay_addr": cfg.relay_addr,
            "web_url": format!("https://{}/#id={}", cfg.relay_addr.split(':').next().unwrap_or(config::DEFAULT_RELAY_ADDR), cfg.host_code),
            "is_elevated": elevate::is_elevated(),
            "service_installed": elevate::is_service_installed(),
            "service_running": elevate::is_service_running(),
            "monitors": monitors,
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
        std::process::exit(0);
    }

    // Ensure crisp capture and coordinate mapping on HiDPI / 4K monitors
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("No se pudo iniciar el runtime async"),
    );

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("LapiDesk")
        .with_inner_size([520.0, 590.0])
        .with_min_inner_size([480.0, 520.0])
        .with_drag_and_drop(true);

    if let Some(icon) = load_viewport_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport,
        ..Default::default()
    };

    let snap_path = std::env::args()
        .skip_while(|a| a != "--snap")
        .nth(1)
        .map(std::path::PathBuf::from);

    let res = eframe::run_native(
        "LapiDesk",
        options,
        Box::new(move |_cc| Ok(Box::new(LapiDeskApp::new(Arc::clone(&rt), snap_path)))),
    );

    if let Err(e) = res {
        eprintln!("Error iniciando LapiDesk: {}", e);
        std::process::exit(1);
    }
    std::process::exit(0);
}
