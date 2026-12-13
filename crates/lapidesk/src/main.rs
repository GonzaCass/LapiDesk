#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod bridge;
mod capture;
mod clipboard;
mod config;
mod elevate;
mod files;
mod host;
mod input;
mod keyhook;
mod notify;
mod tray;
mod updater;
mod viewer;

use bridge::{make_ui_notifier, start_local_bridge, AppCore, WindowCmd};
use std::sync::{Arc, Mutex};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::windows::WindowExtWindows;
use tao::window::{Fullscreen, Icon, WindowBuilder};
use tokio::sync::broadcast;
use tracing_subscriber::EnvFilter;
use tray::{AppTray, TrayAction};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use wry::{DragDropEvent, WebViewBuilder};

pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn load_tao_icon() -> Option<Icon> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

#[derive(Debug, Clone)]
enum UserEvent {
    BringToFront,
    ToggleFullscreen,
    CopyQuickLink,
    Quit,
}

fn main() {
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

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let mut wb = WindowBuilder::new()
        .with_title("LapiDesk")
        .with_inner_size(LogicalSize::new(1120.0, 740.0))
        .with_min_inner_size(LogicalSize::new(860.0, 600.0));
    if let Some(icon) = load_tao_icon() {
        wb = wb.with_window_icon(Some(icon));
    }
    let window = Arc::new(wb.build(&event_loop).expect("No se pudo crear la ventana"));
    keyhook::set_main_hwnd(window.hwnd());

    let (state_tx, _) = broadcast::channel::<()>(64);
    let (win_tx, win_rx) = std::sync::mpsc::channel::<WindowCmd>();
    let ui = make_ui_notifier(state_tx.clone(), win_tx.clone());
    let core = Arc::new(Mutex::new(AppCore::new(Arc::clone(&rt), ui, win_tx)));
    let (url, _token) = start_local_bridge(&rt, Arc::clone(&core), state_tx);

    // Forward WindowCmd from backend to tao EventLoop
    let proxy_w = proxy.clone();
    std::thread::spawn(move || {
        while let Ok(cmd) = win_rx.recv() {
            let ev = match cmd {
                WindowCmd::BringToFront => UserEvent::BringToFront,
                WindowCmd::ToggleFullscreen => UserEvent::ToggleFullscreen,
                WindowCmd::Quit => UserEvent::Quit,
            };
            let _ = proxy_w.send_event(ev);
        }
    });

    // System tray integration (lives on the main UI thread)
    let tray = AppTray::try_new();
    let has_tray = tray.is_some();

    // Native WebView2 via wry with real Windows file Drag & Drop support
    let core_dd = Arc::clone(&core);
    let win_dd = Arc::clone(&window);
    let _webview = WebViewBuilder::new()
        .with_url(&url)
        .with_devtools(cfg!(debug_assertions))
        .with_drag_drop_handler(move |ev| {
            if let DragDropEvent::Drop { paths, position } = ev {
                let w = win_dd.inner_size().width.max(1) as f32;
                let norm_x = (position.0 as f32 / w).clamp(0.0, 1.0);
                core_dd.lock().unwrap().handle_file_drop(paths, norm_x);
                return true;
            }
            false
        })
        .build(&window)
        .expect("No se pudo iniciar WebView2 (asegurate de tener Microsoft Edge WebView2 Runtime)");

    let core_ev = Arc::clone(&core);
    let win_ev = Arc::clone(&window);
    let mut is_fullscreen = false;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(
            std::time::Instant::now() + std::time::Duration::from_millis(150),
        );

        if let Some(act) = tray.as_ref().and_then(|t| t.poll_action()) {
            match act {
                TrayAction::Open => {
                    win_ev.set_visible(true);
                    win_ev.set_minimized(false);
                    win_ev.set_focus();
                }
                TrayAction::CopyQuickLink => {
                    let mut c = core_ev.lock().unwrap();
                    let link = c.web_share_url();
                    let _ = clipboard::write_clipboard_text(&link);
                    c.toast = Some((
                        "Enlace Quick Connect copiado".to_string(),
                        std::time::Instant::now(),
                    ));
                    c.ui.notify();
                }
                TrayAction::Quit => {
                    core_ev.lock().unwrap().shutdown();
                    *control_flow = ControlFlow::Exit;
                    std::process::exit(0);
                }
            }
        }

        match event {
            Event::UserEvent(UserEvent::BringToFront) => {
                win_ev.set_visible(true);
                win_ev.set_minimized(false);
                win_ev.set_focus();
            }
            Event::UserEvent(UserEvent::ToggleFullscreen) => {
                is_fullscreen = !is_fullscreen;
                if is_fullscreen {
                    win_ev.set_fullscreen(Some(Fullscreen::Borderless(None)));
                } else {
                    win_ev.set_fullscreen(None);
                }
            }
            Event::UserEvent(UserEvent::CopyQuickLink) => {
                let mut c = core_ev.lock().unwrap();
                let link = c.web_share_url();
                let _ = clipboard::write_clipboard_text(&link);
                c.toast = Some((
                    "Enlace Quick Connect copiado".to_string(),
                    std::time::Instant::now(),
                ));
                c.ui.notify();
            }
            Event::UserEvent(UserEvent::Quit) => {
                core_ev.lock().unwrap().shutdown();
                *control_flow = ControlFlow::Exit;
                std::process::exit(0);
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if has_tray {
                    win_ev.set_visible(false);
                } else {
                    core_ev.lock().unwrap().shutdown();
                    *control_flow = ControlFlow::Exit;
                    std::process::exit(0);
                }
            }
            _ => {}
        }
    });
}
