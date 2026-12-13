use crate::config::{AppConfig, UnattendedConfig, DEFAULT_RELAY_ADDR};
use crate::elevate;
use crate::files::{TransferDirection, TransferList, TransferStatus};
use crate::host::{start_host, ApprovalDecision, ChatEntry, HostHandle, HostShared, HostState};
use crate::theme::{
    self, BtnVariant, ACCENT_CYAN, BG_CANVAS, BG_INSET, BG_SIDEBAR, BG_SURFACE, BORDER_SUBTLE,
    DANGER, SUCCESS, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARNING,
};
use crate::tray::{AppTray, TrayAction};
use crate::updater::{self, UpdateState, CURRENT_VERSION, GITHUB_REPO};
use crate::viewer::{connect_viewer, ViewerSession, ViewerStatus};
use crate::APP_ICON_PNG;
use egui::{
    Align2, Color32, ColorImage, FontId, Key, Margin, PointerButton, Rect, RichText, Rounding,
    Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2,
};
use lapidesk_protocol::{
    format_bytes, format_code, generate_password, normalize_code, FileTarget, MouseBtn,
    SessionMessage, DEFAULT_RELAY_PORT,
};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;

const HUB_SIZE: Vec2 = Vec2::new(520.0, 590.0);
const VIEWER_SIZE: Vec2 = Vec2::new(1180.0, 720.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HubTab {
    Share,
    Connect,
    Settings,
}

struct ViewerTab {
    id: u64,
    title: String,
    session: ViewerSession,
    remote_texture: Option<TextureHandle>,
    last_fb_version: u64,
    last_mouse_norm: Option<(f32, f32)>,
    prev_ctrl: bool,
    prev_shift: bool,
    prev_alt: bool,
    show_shortcuts_menu: bool,
}

pub struct LapiDeskApp {
    rt: Arc<Runtime>,
    config: AppConfig,
    tab: HubTab,
    theme_initialized: bool,
    logo_texture: Option<TextureHandle>,
    qr_texture: Option<TextureHandle>,
    qr_cached_url: String,

    // Host state
    host_password: String,
    show_host_password: bool,
    host_shared: Arc<HostShared>,
    host_handle: Option<HostHandle>,
    auto_started_host: bool,
    service_installed: bool,
    service_running: bool,
    unattended_pass_input: String,

    // Embedded local relay (Settings -> Advanced)
    local_relay_shutdown: Option<oneshot::Sender<()>>,
    local_relay_running: bool,

    // Viewer connect form & renameable recent peers
    remote_code_input: String,
    remote_pass_input: String,
    show_remote_pass: bool,
    connect_error: Option<String>,
    renaming_peer_code: Option<String>,
    rename_peer_input: String,

    // Multi-session viewer tabs (None = Home/Hub tab, Some(idx) = viewer_tabs[idx])
    viewer_tabs: Vec<ViewerTab>,
    active_viewer_tab: Option<usize>,
    next_tab_id: u64,
    is_fullscreen: bool,

    // GitHub Releases auto-updater
    update_state: Arc<Mutex<UpdateState>>,
    update_checked: bool,

    // Shared transfers, chat, tray & toast
    transfers: TransferList,
    show_transfers_drawer: bool,
    show_chat_drawer: bool,
    chat_input: String,
    tray: Option<AppTray>,
    status_toast: Option<(String, std::time::Instant)>,

    // Optional self-screenshot path (--snap)
    snap_path: Option<std::path::PathBuf>,
    snap_frames: u8,
}

impl LapiDeskApp {
    pub fn new(rt: Arc<Runtime>, snap_path: Option<std::path::PathBuf>) -> Self {
        let config = AppConfig::load();
        let service_installed = elevate::is_service_installed();
        let service_running = if service_installed {
            elevate::is_service_running()
        } else {
            false
        };
        let unattended = UnattendedConfig::load();
        let host_password = unattended
            .as_ref()
            .map(|u| u.fixed_password.clone())
            .unwrap_or_else(generate_password);
        let unattended_pass_input = unattended
            .as_ref()
            .map(|u| u.fixed_password.clone())
            .unwrap_or_else(generate_password);
        let transfers: TransferList = Arc::new(Mutex::new(Vec::new()));
        let host_shared = Arc::new(HostShared::new(
            host_password.clone(),
            config.clipboard_sync,
            config.require_approval,
            config.trusted_viewers.clone(),
            Arc::clone(&transfers),
        ));
        host_shared.set_watch_peers(
            config
                .recent_peers
                .iter()
                .map(|p| p.code.clone())
                .collect(),
        );
        let tray = AppTray::try_new();

        Self {
            rt,
            config,
            tab: HubTab::Share,
            theme_initialized: false,
            logo_texture: None,
            qr_texture: None,
            qr_cached_url: String::new(),
            host_password,
            show_host_password: true,
            host_shared,
            host_handle: None,
            auto_started_host: false,
            service_installed,
            service_running,
            unattended_pass_input,
            local_relay_shutdown: None,
            local_relay_running: false,
            remote_code_input: String::new(),
            remote_pass_input: String::new(),
            show_remote_pass: false,
            connect_error: None,
            renaming_peer_code: None,
            rename_peer_input: String::new(),
            viewer_tabs: Vec::new(),
            active_viewer_tab: None,
            next_tab_id: 1,
            is_fullscreen: false,
            update_state: Arc::new(Mutex::new(UpdateState::Idle)),
            update_checked: false,
            transfers,
            show_transfers_drawer: false,
            show_chat_drawer: false,
            chat_input: String::new(),
            tray,
            status_toast: None,
            snap_path,
            snap_frames: 0,
        }
    }

    fn init_once(&mut self, ctx: &egui::Context) {
        if self.theme_initialized {
            return;
        }
        self.theme_initialized = true;
        theme::setup_fonts_and_style(ctx);

        if let Ok(img) = image::load_from_memory(APP_ICON_PNG) {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let color_img =
                ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
            self.logo_texture = Some(ctx.load_texture(
                "lapidesk_retro_logo",
                color_img,
                TextureOptions::NEAREST,
            ));
        }
    }

    fn web_share_url(&self) -> String {
        let host = self
            .config
            .relay_addr
            .trim()
            .trim_start_matches("https://")
            .trim_start_matches("tls://")
            .split(':')
            .next()
            .unwrap_or(DEFAULT_RELAY_ADDR);
        format!(
            "https://{}/#id={}&p={}",
            host,
            self.config.host_code,
            self.host_password.trim()
        )
    }

    fn sync_watch_peers(&self) {
        self.host_shared.set_watch_peers(
            self.config
                .recent_peers
                .iter()
                .map(|p| p.code.clone())
                .collect(),
        );
    }

    fn sync_key_hooks(&self) {
        for (i, t) in self.viewer_tabs.iter().enumerate() {
            t.session.set_hook_active(self.active_viewer_tab == Some(i));
        }
    }

    fn ensure_qr_texture(&mut self, ctx: &egui::Context) {
        let url = self.web_share_url();
        if self.qr_texture.is_some() && self.qr_cached_url == url {
            return;
        }
        if let Ok(code) = qrcode::QrCode::new(url.as_bytes()) {
            let dim = code.width();
            let quiet = 2usize;
            let total = dim + quiet * 2;
            let mut rgba = vec![255u8; total * total * 4];
            for y in 0..dim {
                for x in 0..dim {
                    if code[(x, y)] == qrcode::Color::Dark {
                        let px = ((y + quiet) * total + (x + quiet)) * 4;
                        rgba[px] = 11;
                        rgba[px + 1] = 15;
                        rgba[px + 2] = 25;
                        rgba[px + 3] = 255;
                    }
                }
            }
            let img = ColorImage::from_rgba_unmultiplied([total, total], &rgba);
            self.qr_texture = Some(ctx.load_texture("lapidesk_qr", img, TextureOptions::NEAREST));
            self.qr_cached_url = url;
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some((msg.into(), std::time::Instant::now()));
    }

    fn start_host_service(&mut self, ctx: &egui::Context) {
        self.stop_host_service();
        let _guard = self.rt.enter();
        *self.host_shared.password.lock().unwrap() = self.host_password.clone();
        let handle = start_host(
            self.config.relay_addr.trim().to_string(),
            self.config.host_code.clone(),
            Arc::clone(&self.host_shared),
            ctx.clone(),
        );
        self.host_handle = Some(handle);
    }

    fn stop_host_service(&mut self) {
        if let Some(h) = self.host_handle.take() {
            h.stop();
        }
        *self.host_shared.state.lock().unwrap() = HostState::Stopped;
    }

    fn toggle_local_relay(&mut self) {
        if self.local_relay_running {
            if let Some(tx) = self.local_relay_shutdown.take() {
                let _ = tx.send(());
            }
            self.local_relay_running = false;
            self.show_toast("Relay local detenido");
        } else {
            let (tx, rx) = oneshot::channel();
            let rt = Arc::clone(&self.rt);
            rt.spawn(async move {
                let bind = format!("0.0.0.0:{}", DEFAULT_RELAY_PORT);
                if let Ok(listener) = tokio::net::TcpListener::bind(&bind).await {
                    let _ = lapidesk_relay::run_relay(listener, Some(rx)).await;
                }
            });
            self.local_relay_shutdown = Some(tx);
            self.local_relay_running = true;
            self.show_toast(format!("Relay local activo en puerto {}", DEFAULT_RELAY_PORT));
        }
    }

    fn start_viewer_connection(&mut self, ctx: &egui::Context) {
        let code = normalize_code(&self.remote_code_input);
        if code.len() < 4 {
            self.connect_error = Some("Ingresá un ID remoto válido.".to_string());
            return;
        }
        if self.remote_pass_input.trim().is_empty() {
            self.connect_error = Some("Ingresá la contraseña del equipo remoto.".to_string());
            return;
        }
        self.connect_error = None;
        self.config.remember_peer(&code, &format_code(&code));
        self.sync_watch_peers();

        let initial_title = self
            .config
            .recent_peers
            .iter()
            .find(|p| p.code == code)
            .map(|p| p.label.clone())
            .unwrap_or_else(|| format_code(&code));

        let was_empty = self.viewer_tabs.is_empty();

        let _guard = self.rt.enter();
        let session = connect_viewer(
            self.config.relay_addr.trim().to_string(),
            self.config.host_code.clone(),
            code,
            self.remote_pass_input.trim().to_string(),
            self.config.clipboard_sync,
            self.config.auto_quality,
            self.config.quality,
            self.config.max_fps,
            Arc::clone(&self.transfers),
            ctx.clone(),
        );
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        self.viewer_tabs.push(ViewerTab {
            id: tab_id,
            title: initial_title,
            session,
            remote_texture: None,
            last_fb_version: 0,
            last_mouse_norm: None,
            prev_ctrl: false,
            prev_shift: false,
            prev_alt: false,
            show_shortcuts_menu: false,
        });
        self.active_viewer_tab = Some(self.viewer_tabs.len() - 1);
        self.sync_key_hooks();
        if was_empty {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(VIEWER_SIZE));
        }
    }

    fn close_viewer_tab(&mut self, idx: usize, ctx: &egui::Context) {
        if idx >= self.viewer_tabs.len() {
            return;
        }
        let removed = self.viewer_tabs.remove(idx);
        removed.session.disconnect();

        if self.viewer_tabs.is_empty() {
            self.active_viewer_tab = None;
            if self.is_fullscreen {
                self.is_fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(HUB_SIZE));
        } else if let Some(cur) = self.active_viewer_tab {
            if cur == idx {
                self.active_viewer_tab = Some(idx.min(self.viewer_tabs.len() - 1));
            } else if cur > idx {
                self.active_viewer_tab = Some(cur - 1);
            }
        }
        self.sync_key_hooks();
    }
}

impl eframe::App for LapiDeskApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.init_once(ctx);

        if !self.auto_started_host {
            self.auto_started_host = true;
            if !self.service_running {
                self.start_host_service(ctx);
            }
        }

        if !self.update_checked {
            self.update_checked = true;
            updater::check_for_updates(Arc::clone(&self.update_state), ctx.clone());
        }

        // Handle System Tray menu / click events
        if let Some(action) = self.tray.as_ref().and_then(|t| t.poll_action()) {
            match action {
                TrayAction::Open => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                TrayAction::CopyQuickLink => {
                    let link = self.web_share_url();
                    let _ = crate::clipboard::write_clipboard_text(&link);
                    self.show_toast("Enlace Quick Connect copiado");
                }
                TrayAction::Quit => {
                    self.on_exit();
                    std::process::exit(0);
                }
            }
        }
        // Keep tray events responsive even when idle
        if self.tray.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        if !self.viewer_tabs.is_empty() {
            self.render_session_tab_bar(ctx);
        }

        if let Some(tab_idx) = self.active_viewer_tab {
            if tab_idx < self.viewer_tabs.len() {
                self.render_viewer_screen(ctx, tab_idx);
            } else {
                self.active_viewer_tab = None;
                self.sync_key_hooks();
                self.render_tailremote_hub(ctx);
            }
        } else {
            self.render_tailremote_hub(ctx);
        }

        if let Some(path) = self.snap_path.clone() {
            let mut saved = false;
            ctx.input(|i| {
                for ev in &i.raw.events {
                    if let egui::Event::Screenshot { image, .. } = ev {
                        let [w, h] = image.size;
                        let rgba: Vec<u8> =
                            image.pixels.iter().flat_map(|c| c.to_array()).collect();
                        if let Some(buf) = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
                            w as u32, h as u32, rgba,
                        ) {
                            let _ = buf.save(&path);
                            saved = true;
                        }
                    }
                }
            });
            if saved {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                self.snap_frames = self.snap_frames.saturating_add(1);
                if self.snap_frames == 4 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
                }
                ctx.request_repaint();
            }
        }
    }

    fn on_exit(&mut self) {
        self.stop_host_service();
        for tab in self.viewer_tabs.drain(..) {
            tab.session.disconnect();
        }
        if let Some(tx) = self.local_relay_shutdown.take() {
            let _ = tx.send(());
        }
    }
}

impl LapiDeskApp {
    /// Browser-style top tab strip shown whenever at least one remote session is open:
    /// `[ Inicio ]  [ ● PC-1 × ]  [ ● PC-2 × ]  [ + ]`
    fn render_session_tab_bar(&mut self, ctx: &egui::Context) {
        let mut switch_to: Option<Option<usize>> = None;
        let mut close_idx: Option<usize> = None;
        let mut open_new_tab = false;

        egui::TopBottomPanel::top("session_tab_bar")
            .exact_height(36.0)
            .frame(
                egui::Frame::none()
                    .fill(BG_CANVAS)
                    .inner_margin(Margin::symmetric(10.0, 4.0)),
            )
            .show(ctx, |ui| {
                let r = ui.max_rect().expand2(Vec2::new(10.0, 4.0));
                ui.painter().line_segment(
                    [r.left_bottom(), r.right_bottom()],
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );

                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    // Home / Hub tab
                    let home_active = self.active_viewer_tab.is_none();
                    if theme::button(
                        ui,
                        None,
                        26.0,
                        "Inicio",
                        if home_active {
                            BtnVariant::Primary
                        } else {
                            BtnVariant::Ghost
                        },
                    )
                    .clicked()
                    {
                        switch_to = Some(None);
                    }

                    // Active remote session tabs
                    for (idx, tab) in self.viewer_tabs.iter().enumerate() {
                        let is_active = self.active_viewer_tab == Some(idx);
                        let st = tab.session.status.lock().unwrap().clone();
                        let dot_col = match &st {
                            ViewerStatus::Connected { .. } => SUCCESS,
                            ViewerStatus::Connecting
                            | ViewerStatus::WaitingApproval { .. }
                            | ViewerStatus::Reconnecting { .. } => WARNING,
                            ViewerStatus::Error(_) => DANGER,
                            ViewerStatus::Disconnected => TEXT_MUTED,
                        };
                        let label = match &st {
                            ViewerStatus::Connected { host_name } if !host_name.is_empty() => {
                                host_name.clone()
                            }
                            ViewerStatus::WaitingApproval { host_name }
                                if !host_name.is_empty() =>
                            {
                                format!("{} (esperando...)", host_name)
                            }
                            _ => tab.title.clone(),
                        };

                        let fill = if is_active { BG_SURFACE } else { BG_SIDEBAR };
                        let stroke = if is_active {
                            Stroke::new(1.0, ACCENT_CYAN)
                        } else {
                            Stroke::new(1.0, BORDER_SUBTLE)
                        };
                        egui::Frame::none()
                            .fill(fill)
                            .rounding(Rounding::same(7.0))
                            .stroke(stroke)
                            .inner_margin(Margin::symmetric(8.0, 3.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let (dot_rect, _) = ui
                                        .allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                    ui.painter().circle_filled(dot_rect.center(), 3.5, dot_col);

                                    let resp = ui.add(
                                        egui::Label::new(
                                            RichText::new(label)
                                                .size(12.0)
                                                .strong()
                                                .color(if is_active {
                                                    TEXT_PRIMARY
                                                } else {
                                                    TEXT_SECONDARY
                                                }),
                                        )
                                        .sense(Sense::click()),
                                    );
                                    if resp.clicked() {
                                        switch_to = Some(Some(idx));
                                    }

                                    let close_resp = ui.add(
                                        egui::Label::new(
                                            RichText::new("✕")
                                                .size(11.0)
                                                .color(TEXT_MUTED),
                                        )
                                        .sense(Sense::click()),
                                    );
                                    if close_resp.clicked() {
                                        close_idx = Some(idx);
                                    }
                                });
                            });
                    }

                    // "+" New connection tab button
                    if theme::button(ui, Some(28.0), 26.0, "+", BtnVariant::Secondary)
                        .on_hover_text("Nueva conexión")
                        .clicked()
                    {
                        open_new_tab = true;
                    }
                });
            });

        if let Some(target) = switch_to {
            self.active_viewer_tab = target;
            self.sync_key_hooks();
        }
        if open_new_tab {
            self.active_viewer_tab = None;
            self.tab = HubTab::Connect;
            self.sync_key_hooks();
        }
        if let Some(idx) = close_idx {
            self.close_viewer_tab(idx, ctx);
        }
    }

    /// TailRemote-inspired compact 520px Hub:
    /// - Clean 48px header with brand icon, centered segmented tabs (Compartir | Conectar | Ajustes), and status pill
    /// - Single-column elevated cards with hairline dividers
    /// - Subtle footer bar
    fn render_tailremote_hub(&mut self, ctx: &egui::Context) {
        let host_state = self.host_shared.state.lock().unwrap().clone();

        // Sync rotated password from HostShared (e.g. after a remote session disconnects)
        if !self.service_running {
            let shared_pw = self.host_shared.password.lock().unwrap().clone();
            if shared_pw != self.host_password && !shared_pw.is_empty() {
                self.host_password = shared_pw;
                self.qr_cached_url.clear(); // force QR & quick-connect URL refresh
            }
        }

        // --- TOP BAR (TailRemote titlebarBar) ---
        egui::TopBottomPanel::top("hub_header")
            .exact_height(52.0)
            .frame(
                egui::Frame::none()
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::symmetric(16.0, 10.0)),
            )
            .show(ctx, |ui| {
                let r = ui.max_rect().expand2(Vec2::new(16.0, 10.0));
                ui.painter().line_segment(
                    [r.left_bottom(), r.right_bottom()],
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );

                ui.horizontal_centered(|ui| {
                    // Left: crisp retro-bit icon + brand
                    if let Some(tex) = &self.logo_texture {
                        ui.add(
                            egui::Image::new(tex)
                                .fit_to_exact_size(Vec2::splat(26.0))
                                .rounding(Rounding::same(5.0)),
                        );
                    }
                    ui.label(
                        RichText::new("LapiDesk")
                            .size(15.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );

                    ui.add_space(12.0);

                    // Center: TailRemote-style segmented pill tabs
                    let sel = match self.tab {
                        HubTab::Share => 0,
                        HubTab::Connect => 1,
                        HubTab::Settings => 2,
                    };
                    if let Some(idx) = theme::segmented_control(
                        ui,
                        &["Compartir", "Conectar", "Ajustes"],
                        sel,
                        30.0,
                    ) {
                        self.tab = match idx {
                            0 => HubTab::Share,
                            1 => HubTab::Connect,
                            _ => HubTab::Settings,
                        };
                    }

                    // Right: live status pill
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (txt, col) = if self.service_running {
                            ("Servicio", SUCCESS)
                        } else {
                            match &host_state {
                                HostState::Online => ("En línea", SUCCESS),
                                HostState::Connecting => ("Conectando", WARNING),
                                HostState::InSession { .. } => ("En sesión", ACCENT_CYAN),
                                HostState::Stopped => ("Pausado", TEXT_MUTED),
                                HostState::Error(_) => ("Offline", DANGER),
                            }
                        };
                        theme::status_pill(ui, txt, col);
                    });
                });
            });

        // Auto-update banner if a newer GitHub Release was found
        let upd_snapshot = self.update_state.lock().unwrap().clone();
        match upd_snapshot {
            UpdateState::Available(info) => {
                egui::TopBottomPanel::top("update_banner")
                    .frame(
                        egui::Frame::none()
                            .fill(Color32::from_rgb(24, 34, 48))
                            .inner_margin(Margin::symmetric(16.0, 7.0)),
                    )
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Nueva versión {} disponible",
                                    info.version
                                ))
                                .size(12.0)
                                .strong()
                                .color(ACCENT_CYAN),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if theme::button(
                                        ui,
                                        None,
                                        24.0,
                                        "Actualizar",
                                        BtnVariant::Primary,
                                    )
                                    .clicked()
                                    {
                                        updater::download_and_install(
                                            info.clone(),
                                            Arc::clone(&self.update_state),
                                            ctx.clone(),
                                        );
                                    }
                                    if theme::button(ui, None, 24.0, "Ver", BtnVariant::Ghost)
                                        .clicked()
                                    {
                                        updater::open_url(&info.html_url);
                                    }
                                },
                            );
                        });
                    });
            }
            UpdateState::Downloading(msg) => {
                egui::TopBottomPanel::top("update_banner_dl")
                    .frame(
                        egui::Frame::none()
                            .fill(Color32::from_rgb(24, 34, 48))
                            .inner_margin(Margin::symmetric(16.0, 7.0)),
                    )
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(msg).size(12.0).color(ACCENT_CYAN));
                        });
                    });
            }
            _ => {}
        }

        // --- FOOTER BAR (TailRemote footerBar) ---
        egui::TopBottomPanel::bottom("hub_footer")
            .exact_height(34.0)
            .frame(
                egui::Frame::none()
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::symmetric(18.0, 6.0)),
            )
            .show(ctx, |ui| {
                let r = ui.max_rect().expand2(Vec2::new(18.0, 6.0));
                ui.painter().line_segment(
                    [r.left_top(), r.right_top()],
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new("Cifrado E2E • TLS 1.3")
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );
                    let tr_count = self.transfers.lock().unwrap().len();
                    if tr_count > 0 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let label = format!("Archivos recibidos ({})", tr_count);
                            if theme::button(ui, None, 22.0, &label, BtnVariant::Ghost).clicked() {
                                let dir = AppConfig::downloads_dir();
                                let _ = std::process::Command::new("explorer").arg(dir).spawn();
                            }
                        });
                    }
                });
            });

        if self.show_chat_drawer && matches!(host_state, HostState::InSession { .. }) {
            self.render_chat_drawer(ctx, None);
        }

        // --- MAIN SINGLE-COLUMN HUB CONTENT ---
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(BG_CANVAS)
                    .inner_margin(Margin::symmetric(18.0, 16.0)),
            )
            .show(ctx, |ui| {
                // Smoothly fading toast notification banner
                if let Some((msg, when)) = &self.status_toast {
                    let elapsed = when.elapsed().as_secs_f32();
                    if elapsed < 3.0 {
                        let alpha = if elapsed < 0.18 {
                            elapsed / 0.18
                        } else if elapsed > 2.55 {
                            ((3.0 - elapsed) / 0.45).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        let w = ui.available_width();
                        let (tr, _) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::hover());
                        ui.painter().rect_filled(
                            tr,
                            Rounding::same(8.0),
                            Color32::from_rgba_unmultiplied(46, 46, 52, (alpha * 235.0) as u8),
                        );
                        ui.painter().text(
                            egui::pos2(tr.left() + 12.0, tr.center().y),
                            Align2::LEFT_CENTER,
                            msg,
                            FontId::proportional(12.0),
                            Color32::from_rgba_unmultiplied(242, 242, 245, (alpha * 255.0) as u8),
                        );
                        ui.add_space(10.0);
                        ctx.request_repaint();
                    }
                }

                // First-time connection approval card (only for unknown viewers; skipped for trusted/unattended)
                let pending_info = self
                    .host_shared
                    .pending_approval
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|p| (p.viewer_name.clone(), p.viewer_id.clone()));

                if let Some((v_name, _v_id)) = pending_info {
                    let w = ui.available_width();
                    egui::Frame::none()
                        .fill(Color32::from_rgb(36, 36, 42))
                        .rounding(Rounding::same(12.0))
                        .stroke(Stroke::new(1.0_f32, WARNING))
                        .inner_margin(Margin::same(14.0))
                        .show(ui, |ui| {
                            let iw = w - 28.0;
                            ui.set_width(iw);
                            ui.label(
                                RichText::new(format!("{} quiere conectarse a tu PC", v_name))
                                    .size(14.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Si elegís 'Confiar siempre', no volverá a pedir confirmación.",
                                )
                                .size(11.5)
                                .color(TEXT_SECONDARY),
                            );
                            ui.add_space(10.0);
                            let mut decision: Option<ApprovalDecision> = None;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if theme::button(
                                    ui,
                                    None,
                                    32.0,
                                    "Confiar siempre",
                                    BtnVariant::Primary,
                                )
                                .clicked()
                                {
                                    decision = Some(ApprovalDecision::AllowAndTrust);
                                }
                                if theme::button(
                                    ui,
                                    None,
                                    32.0,
                                    "Solo esta vez",
                                    BtnVariant::Secondary,
                                )
                                .clicked()
                                {
                                    decision = Some(ApprovalDecision::AllowOnce);
                                }
                                if theme::button(ui, None, 32.0, "Rechazar", BtnVariant::Danger)
                                    .clicked()
                                {
                                    decision = Some(ApprovalDecision::Reject);
                                }
                            });
                            if let Some(d) = decision {
                                if let Some(pending) =
                                    self.host_shared.pending_approval.lock().unwrap().take()
                                {
                                    let _ = pending.responder.send(d);
                                }
                            }
                        });
                    ui.add_space(12.0);
                }

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.tab {
                        HubTab::Share => self.render_share_tab(ctx, ui, &host_state),
                        HubTab::Connect => self.render_connect_tab(ctx, ui),
                        HubTab::Settings => self.render_settings_tab(ctx, ui),
                    });
            });
    }

    /// Tab 1: TailRemote-style Hero Share Card (QR + ID + Password + Web Link + Quick Controls)
    fn render_share_tab(&mut self, ctx: &egui::Context, ui: &mut Ui, host_state: &HostState) {
        self.ensure_qr_texture(ctx);
        let w = ui.available_width();
        let formatted_id = format_code(&self.config.host_code);
        let share_url = self.web_share_url();

        // --- HERO CARD ---
        egui::Frame::none()
            .fill(BG_SURFACE)
            .rounding(Rounding::same(14.0))
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .inner_margin(Margin::same(18.0))
            .show(ui, |ui| {
                let iw = w - 36.0;
                ui.set_width(iw);

                // Top split: Crisp 132x132 QR on left, ID + Password on right
                let qr_size = 132.0;
                let gap = 16.0;
                let right_w = (iw - qr_size - gap).max(180.0);

                let (row_rect, _) =
                    ui.allocate_exact_size(Vec2::new(iw, qr_size), Sense::hover());

                // Left: White-framed QR Code
                let qr_rect = Rect::from_min_size(row_rect.min, Vec2::splat(qr_size));
                ui.painter().rect(
                    qr_rect,
                    Rounding::same(10.0),
                    Color32::WHITE,
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );
                if let Some(tex) = &self.qr_texture {
                    ui.painter().image(
                        tex.id(),
                        qr_rect.shrink(5.0),
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }

                // Right: ID + Password aligned to exact 132px height
                let right_rect = Rect::from_min_size(
                    egui::pos2(row_rect.left() + qr_size + gap, row_rect.top()),
                    Vec2::new(right_w, qr_size),
                );
                let mut r_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                );
                r_ui.spacing_mut().item_spacing.y = 4.0;

                r_ui.label(
                    RichText::new("ID DE ESTE EQUIPO")
                        .size(10.0)
                        .strong()
                        .color(TEXT_MUTED),
                );
                let (id_well, _) =
                    r_ui.allocate_exact_size(Vec2::new(right_w, 42.0), Sense::hover());
                r_ui.painter().rect(
                    id_well,
                    Rounding::same(8.0),
                    BG_INSET,
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );
                r_ui.painter().text(
                    egui::pos2(id_well.left() + 12.0, id_well.center().y),
                    Align2::LEFT_CENTER,
                    &formatted_id,
                    FontId::monospace(21.0),
                    ACCENT_CYAN,
                );

                r_ui.add_space(10.0);
                r_ui.label(
                    RichText::new("CONTRASEÑA")
                        .size(10.0)
                        .strong()
                        .color(TEXT_MUTED),
                );

                let btn_w = 56.0;
                let inp_w = (right_w - btn_w * 2.0 - 10.0).max(80.0);
                r_ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    let resp = theme::text_input(
                        ui,
                        inp_w,
                        36.0,
                        &mut self.host_password,
                        "Clave",
                        !self.show_host_password,
                        true,
                        14.0,
                    );
                    if resp.changed() {
                        *self.host_shared.password.lock().unwrap() = self.host_password.clone();
                    }
                    if theme::button(
                        ui,
                        Some(btn_w),
                        36.0,
                        if self.show_host_password { "Ocul." } else { "Ver" },
                        BtnVariant::Secondary,
                    )
                    .clicked()
                    {
                        self.show_host_password = !self.show_host_password;
                    }
                    if theme::button(ui, Some(btn_w), 36.0, "Nueva", BtnVariant::Secondary)
                        .clicked()
                    {
                        self.host_password = generate_password();
                        *self.host_shared.password.lock().unwrap() = self.host_password.clone();
                        self.show_toast("Nueva contraseña generada");
                    }
                });

                ui.add_space(14.0);

                // TailRemote-style monospace URL bar
                let (url_well, _) = ui.allocate_exact_size(Vec2::new(iw, 34.0), Sense::hover());
                ui.painter().rect(
                    url_well,
                    Rounding::same(8.0),
                    BG_INSET,
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );
                ui.painter().text(
                    egui::pos2(url_well.left() + 12.0, url_well.center().y),
                    Align2::LEFT_CENTER,
                    &share_url,
                    FontId::monospace(12.0),
                    TEXT_SECONDARY,
                );

                ui.add_space(12.0);

                // Two balanced primary/secondary actions
                let half = ((iw - 8.0) * 0.5).floor();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if theme::button(ui, Some(half), 38.0, "Copiar enlace web", BtnVariant::Primary)
                        .clicked()
                    {
                        ui.output_mut(|o| o.copied_text = share_url.clone());
                        self.show_toast("Enlace web copiado");
                    }
                    if theme::button(
                        ui,
                        Some(half),
                        38.0,
                        "Copiar ID y clave",
                        BtnVariant::Secondary,
                    )
                    .clicked()
                    {
                        let txt = format!(
                            "LapiDesk — ID: {} | Clave: {}",
                            formatted_id, self.host_password
                        );
                        ui.output_mut(|o| o.copied_text = txt);
                        self.show_toast("ID y contraseña copiados");
                    }
                });

                if matches!(host_state, HostState::InSession { .. }) {
                    ui.add_space(8.0);
                    let unread = self.host_shared.chat_unread.load(Ordering::Relaxed);
                    let chat_lbl = if unread > 0 {
                        format!("Abrir chat ({})", unread)
                    } else {
                        "Abrir chat con el asistente".to_string()
                    };
                    if theme::button(ui, Some(iw), 34.0, &chat_lbl, BtnVariant::Secondary).clicked()
                    {
                        self.show_chat_drawer = !self.show_chat_drawer;
                        self.host_shared.chat_unread.store(0, Ordering::Relaxed);
                    }
                }

                if let HostState::Error(err) = host_state {
                    ui.add_space(8.0);
                    ui.label(RichText::new(err).size(11.5).color(DANGER));
                } else if let Some(ev) = self.host_shared.last_event.lock().unwrap().clone() {
                    ui.add_space(8.0);
                    ui.label(RichText::new(ev).size(11.5).color(ACCENT_CYAN));
                }
            });

        ui.add_space(14.0);

        // --- QUICK CONTROLS CARD (TailRemote PermissionRow list style) ---
        egui::Frame::none()
            .fill(BG_SURFACE)
            .rounding(Rounding::same(14.0))
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .inner_margin(Margin::symmetric(18.0, 12.0))
            .show(ui, |ui| {
                let iw = w - 36.0;
                ui.set_width(iw);

                // Row 1: Remote access toggle
                if !self.service_running {
                    let mut active = self.host_handle.is_some();
                    if theme::toggle_row(ui, "Permitir conexiones entrantes", &mut active) {
                        if active {
                            self.start_host_service(ctx);
                        } else {
                            self.stop_host_service();
                        }
                    }
                } else {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Servicio permanente (inicia con Windows + UAC)")
                                .size(13.0)
                                .color(TEXT_PRIMARY),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::status_pill(ui, "Activo", SUCCESS);
                        });
                    });
                }

                draw_hairline(ui, iw);

                // Row 2: Clipboard sync toggle
                let mut cb = self.config.clipboard_sync;
                if theme::toggle_row(
                    ui,
                    "Sincronizar portapapeles (texto, imágenes y archivos)",
                    &mut cb,
                ) {
                    self.config.clipboard_sync = cb;
                    self.host_shared
                        .clipboard_sync
                        .store(cb, Ordering::Relaxed);
                    self.config.save();
                }

                draw_hairline(ui, iw);

                // Row 3: Permanent service shortcut
                ui.horizontal(|ui| {
                    ui.set_height(32.0);
                    ui.label(
                        RichText::new("Acceso permanente / Servicio UAC")
                            .size(13.0)
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::button(
                            ui,
                            None,
                            28.0,
                            if self.service_running {
                                "Gestionar ›"
                            } else {
                                "Configurar ›"
                            },
                            BtnVariant::Secondary,
                        )
                        .clicked()
                        {
                            self.tab = HubTab::Settings;
                        }
                    });
                });
            });
    }

    /// Tab 2: Connect to Remote PC + TailRemote-style PeerRow list for Recent Peers
    fn render_connect_tab(&mut self, ctx: &egui::Context, ui: &mut Ui) {
        let w = ui.available_width();

        egui::Frame::none()
            .fill(BG_SURFACE)
            .rounding(Rounding::same(14.0))
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .inner_margin(Margin::same(18.0))
            .show(ui, |ui| {
                let iw = w - 36.0;
                ui.set_width(iw);

                ui.label(
                    RichText::new("Conectar a otro equipo")
                        .size(15.5)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(10.0);

                ui.label(
                    RichText::new("ID DEL EQUIPO REMOTO")
                        .size(10.0)
                        .strong()
                        .color(TEXT_MUTED),
                );
                let id_resp = theme::text_input(
                    ui,
                    iw,
                    42.0,
                    &mut self.remote_code_input,
                    "Ej: 286 646 858",
                    false,
                    true,
                    16.0,
                );

                ui.add_space(10.0);
                ui.label(
                    RichText::new("CONTRASEÑA")
                        .size(10.0)
                        .strong()
                        .color(TEXT_MUTED),
                );

                let mut enter_pressed = false;
                let btn_w = 68.0;
                let pass_w = (iw - btn_w - 8.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let pass_resp = theme::text_input(
                        ui,
                        pass_w,
                        38.0,
                        &mut self.remote_pass_input,
                        "Clave de 6 dígitos",
                        !self.show_remote_pass,
                        true,
                        14.5,
                    );
                    if pass_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        enter_pressed = true;
                    }
                    if theme::button(
                        ui,
                        Some(btn_w),
                        38.0,
                        if self.show_remote_pass { "Ocul." } else { "Ver" },
                        BtnVariant::Secondary,
                    )
                    .clicked()
                    {
                        self.show_remote_pass = !self.show_remote_pass;
                    }
                });

                if id_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    enter_pressed = true;
                }

                if let Some(err) = &self.connect_error {
                    ui.add_space(8.0);
                    ui.label(RichText::new(err).size(12.0).color(DANGER));
                }

                ui.add_space(14.0);
                if theme::button(ui, Some(iw), 40.0, "Conectar ahora", BtnVariant::Primary)
                    .clicked()
                    || enter_pressed
                {
                    self.start_viewer_connection(ctx);
                }
            });

        // Always-visible Persistent Recent Connections section with Alias support
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("CONEXIONES RECIENTES")
                    .size(10.5)
                    .strong()
                    .color(TEXT_MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.remote_code_input.trim().is_empty() {
                    if theme::button(ui, None, 22.0, "+ Guardar ID", BtnVariant::Ghost).clicked() {
                        let c = normalize_code(&self.remote_code_input);
                        if c.len() >= 4 {
                            self.config.remember_peer(&c, &format_code(&c));
                            self.sync_watch_peers();
                            self.renaming_peer_code = Some(c);
                            self.rename_peer_input.clear();
                        }
                    }
                }
            });
        });
        ui.add_space(4.0);

        egui::Frame::none()
            .fill(BG_SURFACE)
            .rounding(Rounding::same(14.0))
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .inner_margin(Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                let iw = w - 28.0;
                ui.set_width(iw);

                if self.config.recent_peers.is_empty() {
                    ui.add_space(10.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Todavía no hay conexiones recientes")
                                .size(12.5)
                                .color(TEXT_SECONDARY),
                        );
                        ui.label(
                            RichText::new(
                                "Cuando te conectes a un equipo aparecerá acá y podrás ponerle un alias.",
                            )
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                    });
                    ui.add_space(10.0);
                } else {
                    let peers = self.config.recent_peers.clone();
                    for (idx, p) in peers.iter().enumerate() {
                        if idx > 0 {
                            draw_hairline(ui, iw);
                        }
                        if self.renaming_peer_code.as_deref() == Some(p.code.as_str()) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let inp_w = (iw - 126.0).max(100.0);
                                let r = theme::text_input(
                                    ui,
                                    inp_w,
                                    32.0,
                                    &mut self.rename_peer_input,
                                    "Alias (ej: PC Mamá, Oficina...)",
                                    false,
                                    false,
                                    13.0,
                                );
                                let enter =
                                    r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                                if theme::button(ui, Some(56.0), 32.0, "OK", BtnVariant::Primary)
                                    .clicked()
                                    || enter
                                {
                                    self.config
                                        .rename_peer(&p.code, &self.rename_peer_input.clone());
                                    self.renaming_peer_code = None;
                                    self.show_toast("Alias guardado");
                                }
                                if theme::button(ui, Some(58.0), 32.0, "Borrar", BtnVariant::Danger)
                                    .clicked()
                                {
                                    self.config.remove_peer(&p.code);
                                    self.sync_watch_peers();
                                    self.renaming_peer_code = None;
                                }
                            });
                        } else {
                            let is_online = self.host_shared.is_peer_online(&p.code);
                            let (row, _) =
                                ui.allocate_exact_size(Vec2::new(iw, 44.0), Sense::hover());

                            // Online / Offline presence dot
                            let dot_center = egui::pos2(row.left() + 8.0, row.top() + 14.0);
                            ui.painter().circle_filled(
                                dot_center,
                                4.0,
                                if is_online { SUCCESS } else { TEXT_MUTED },
                            );

                            ui.painter().text(
                                egui::pos2(row.left() + 20.0, row.top() + 14.0),
                                Align2::LEFT_CENTER,
                                &p.label,
                                FontId::proportional(13.5),
                                TEXT_PRIMARY,
                            );
                            let sub_text = if is_online {
                                format!("{}  •  En línea", format_code(&p.code))
                            } else {
                                format!("{}  •  Desconectado", format_code(&p.code))
                            };
                            ui.painter().text(
                                egui::pos2(row.left() + 20.0, row.top() + 31.0),
                                Align2::LEFT_CENTER,
                                sub_text,
                                FontId::monospace(11.0),
                                if is_online { SUCCESS } else { TEXT_MUTED },
                            );

                            let edit_rect = Rect::from_center_size(
                                egui::pos2(row.right() - 108.0, row.center().y),
                                Vec2::new(66.0, 28.0),
                            );
                            let mut edit_ui =
                                ui.new_child(egui::UiBuilder::new().max_rect(edit_rect));
                            if theme::button(
                                &mut edit_ui,
                                Some(66.0),
                                28.0,
                                "Alias",
                                BtnVariant::Ghost,
                            )
                            .clicked()
                            {
                                self.renaming_peer_code = Some(p.code.clone());
                                self.rename_peer_input = p.label.clone();
                            }

                            let use_rect = Rect::from_center_size(
                                egui::pos2(row.right() - 36.0, row.center().y),
                                Vec2::new(68.0, 28.0),
                            );
                            let mut use_ui =
                                ui.new_child(egui::UiBuilder::new().max_rect(use_rect));
                            if theme::button(
                                &mut use_ui,
                                Some(68.0),
                                28.0,
                                "Usar",
                                BtnVariant::Secondary,
                            )
                            .clicked()
                            {
                                self.remote_code_input = format_code(&p.code);
                            }
                        }
                    }
                }
            });
    }

    /// Tab 3: Settings (Quality, Permanent UAC Service, Mic, and Hidden Relay Config)
    fn render_settings_tab(&mut self, ctx: &egui::Context, ui: &mut Ui) {
        let w = ui.available_width();

        // Card 1: Quality & Audio
        egui::Frame::none()
            .fill(BG_SURFACE)
            .rounding(Rounding::same(14.0))
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                let iw = w - 32.0;
                ui.set_width(iw);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Calidad de video")
                            .size(13.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let sel = if self.config.auto_quality {
                            0
                        } else if self.config.quality <= 50 {
                            1
                        } else if self.config.quality <= 75 {
                            2
                        } else {
                            3
                        };
                        if let Some(idx) = theme::segmented_control(
                            ui,
                            &["Auto", "Baja", "Media", "Alta"],
                            sel,
                            30.0,
                        ) {
                            if idx == 0 {
                                self.config.auto_quality = true;
                            } else {
                                self.config.auto_quality = false;
                                let (q, fps) = match idx {
                                    1 => (45, 20),
                                    2 => (65, 24),
                                    _ => (85, 30),
                                };
                                self.config.quality = q;
                                self.config.max_fps = fps;
                            }
                            self.config.save();
                        }
                    });
                });

                draw_hairline(ui, iw);

                let mut host_mic = self.host_shared.host_mic_enabled.load(Ordering::Relaxed);
                if theme::toggle_row(
                    ui,
                    "Permitir micrófono de este equipo en sesiones",
                    &mut host_mic,
                ) {
                    self.host_shared
                        .host_mic_enabled
                        .store(host_mic, Ordering::Relaxed);
                }

                draw_hairline(ui, iw);

                let mut req_app = self.config.require_approval;
                if theme::toggle_row(
                    ui,
                    "Confirmar conexiones entrantes a esta PC (solo 1.ª vez)",
                    &mut req_app,
                ) {
                    self.config.require_approval = req_app;
                    self.host_shared
                        .require_approval
                        .store(req_app, Ordering::Relaxed);
                    self.config.save();
                }
                ui.label(
                    RichText::new(
                        "Cuando alguien desconocido intenta controlar esta PC, te pide aprobarlo la primera vez. Los equipos en los que confies entran directo.",
                    )
                    .size(11.0)
                    .color(TEXT_MUTED),
                );
                if !self.config.trusted_viewers.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Equipos de confianza guardados: {}",
                                self.config.trusted_viewers.len()
                            ))
                            .size(11.0)
                            .color(TEXT_SECONDARY),
                        );
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if theme::button(ui, None, 22.0, "Revocar todos", BtnVariant::Ghost)
                                    .clicked()
                                {
                                    self.config.trusted_viewers.clear();
                                    self.config.save();
                                    self.host_shared.trusted_viewers.lock().unwrap().clear();
                                    self.show_toast("Equipos de confianza eliminados");
                                }
                            },
                        );
                    });
                }
            });

        ui.add_space(12.0);

        // Card 2: Permanent Access / Windows Service (UAC)
        egui::Frame::none()
            .fill(BG_SURFACE)
            .rounding(Rounding::same(14.0))
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                let iw = w - 32.0;
                ui.set_width(iw);
                let svc_installed = self.service_installed;

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Acceso permanente (Servicio UAC)")
                            .size(14.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (lbl, col) = if self.service_running {
                            ("Activo", SUCCESS)
                        } else if svc_installed {
                            ("Detenido", WARNING)
                        } else {
                            ("Temporal", TEXT_MUTED)
                        };
                        theme::status_pill(ui, lbl, col);
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Instala LapiDesk como servicio con clave fija para conectarte en cualquier momento, incluso tras reiniciar o en carteles UAC.",
                    )
                    .size(11.5)
                    .color(TEXT_SECONDARY),
                );
                ui.add_space(10.0);

                let btn_w = 152.0;
                let pass_w = (iw - btn_w - 8.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    theme::text_input(
                        ui,
                        pass_w,
                        36.0,
                        &mut self.unattended_pass_input,
                        "Clave fija (min 4)",
                        false,
                        true,
                        13.5,
                    );
                    if svc_installed {
                        if theme::button(
                            ui,
                            Some(btn_w),
                            36.0,
                            "Desinstalar servicio",
                            BtnVariant::Danger,
                        )
                        .clicked()
                        {
                            match elevate::uninstall_windows_service() {
                                Ok(m) => {
                                    self.service_installed = elevate::is_service_installed();
                                    self.service_running = elevate::is_service_running();
                                    if !self.service_running {
                                        self.host_password = generate_password();
                                        self.start_host_service(ctx);
                                    }
                                    self.show_toast(m);
                                }
                                Err(e) => self.show_toast(e),
                            }
                        }
                    } else if theme::button(
                        ui,
                        Some(btn_w),
                        36.0,
                        "Instalar servicio",
                        BtnVariant::Primary,
                    )
                    .clicked()
                    {
                        let pass = self.unattended_pass_input.trim().to_string();
                        if pass.len() < 4 {
                            self.show_toast("Usá una clave de al menos 4 caracteres");
                        } else {
                            let cfg = UnattendedConfig {
                                host_code: self.config.host_code.clone(),
                                relay_addr: self.config.relay_addr.clone(),
                                fixed_password: pass.clone(),
                            };
                            self.stop_host_service();
                            match elevate::install_windows_service(Some(cfg)) {
                                Ok(m) => {
                                    self.host_password = pass;
                                    self.service_installed = elevate::is_service_installed();
                                    self.service_running = elevate::is_service_running();
                                    self.show_toast(m);
                                }
                                Err(e) => {
                                    self.start_host_service(ctx);
                                    self.show_toast(e);
                                }
                            }
                        }
                    }
                });
            });

        ui.add_space(12.0);

        // Card 3: Relay Server (Hidden here in Settings)
        egui::Frame::none()
            .fill(BG_SURFACE)
            .rounding(Rounding::same(14.0))
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                let iw = w - 32.0;
                ui.set_width(iw);

                ui.label(
                    RichText::new("Servidor Relay (avanzado)")
                        .size(14.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(8.0);

                let save_w = 88.0;
                let reset_w = 82.0;
                let inp_w = (iw - save_w - reset_w - 12.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    theme::text_input(
                        ui,
                        inp_w,
                        36.0,
                        &mut self.config.relay_addr,
                        DEFAULT_RELAY_ADDR,
                        false,
                        true,
                        13.0,
                    );
                    if theme::button(ui, Some(save_w), 36.0, "Guardar", BtnVariant::Primary)
                        .clicked()
                    {
                        self.config.save();
                        if self.host_handle.is_some() {
                            self.start_host_service(ctx);
                        }
                        self.show_toast("Relay actualizado");
                    }
                    if theme::button(ui, Some(reset_w), 36.0, "Restaurar", BtnVariant::Secondary)
                        .clicked()
                    {
                        self.config.relay_addr = DEFAULT_RELAY_ADDR.to_string();
                        self.config.save();
                        if self.host_handle.is_some() {
                            self.start_host_service(ctx);
                        }
                        self.show_toast("Relay restaurado");
                    }
                });

                draw_hairline(ui, iw);

                let mut local_on = self.local_relay_running;
                if theme::toggle_row(ui, "Relay local integrado (:7878)", &mut local_on) {
                    self.toggle_local_relay();
                }
            });

        // Card 4: Actualizaciones automáticas (GitHub Releases)
        ui.add_space(12.0);
        egui::Frame::none()
            .fill(BG_SURFACE)
            .rounding(Rounding::same(14.0))
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                let iw = w - 32.0;
                ui.set_width(iw);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Actualizaciones (v{})", CURRENT_VERSION))
                            .size(14.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::button(ui, None, 28.0, "GitHub", BtnVariant::Ghost).clicked() {
                            updater::open_url(&format!("https://github.com/{}", GITHUB_REPO));
                        }
                        if theme::button(ui, None, 28.0, "Buscar", BtnVariant::Secondary).clicked()
                        {
                            updater::check_for_updates(Arc::clone(&self.update_state), ctx.clone());
                        }
                    });
                });
                ui.add_space(6.0);
                let upd = self.update_state.lock().unwrap().clone();
                match upd {
                    UpdateState::Idle | UpdateState::UpToDate => {
                        ui.label(
                            RichText::new("Tenés la última versión instalada.")
                                .size(12.0)
                                .color(SUCCESS),
                        );
                    }
                    UpdateState::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Buscando actualizaciones en GitHub...")
                                    .size(12.0)
                                    .color(TEXT_SECONDARY),
                            );
                        });
                    }
                    UpdateState::Available(info) => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Disponible: {}", info.version))
                                    .size(12.5)
                                    .strong()
                                    .color(ACCENT_CYAN),
                            );
                            if theme::button(
                                ui,
                                None,
                                28.0,
                                "Actualizar ahora",
                                BtnVariant::Primary,
                            )
                            .clicked()
                            {
                                updater::download_and_install(
                                    info,
                                    Arc::clone(&self.update_state),
                                    ctx.clone(),
                                );
                            }
                        });
                    }
                    UpdateState::Downloading(msg) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(msg).size(12.0).color(ACCENT_CYAN));
                        });
                    }
                    UpdateState::Error(e) => {
                        ui.label(RichText::new(e).size(11.5).color(WARNING));
                    }
                }
            });
    }

    fn render_viewer_screen(&mut self, ctx: &egui::Context, tab_idx: usize) {
        let mut should_disconnect = false;
        let mut pick_files = false;
        let mut new_quality: Option<(u8, u8)> = None;

        let (
            remote_code,
            status,
            fps,
            ping,
            toast_msg,
            cb_sync_val,
            sys_audio_val,
            mic_val,
            auto_q_val,
            view_only_val,
            capture_os_val,
            secure_desktop_val,
            monitors,
            active_mon,
            unread,
            show_shortcuts_val,
        ) = {
            let tab = &self.viewer_tabs[tab_idx];
            let v = &tab.session;
            let st = v.status.lock().unwrap().clone();
            let fps = v.fps.load(Ordering::Relaxed);
            let ping = v.ping_ms.load(Ordering::Relaxed);
            let toast = v
                .toast
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|(m, t)| (t.elapsed() < Duration::from_secs(4)).then(|| m.clone()));
            let cb = v.clipboard_sync.load(Ordering::Relaxed);
            let sa = v.system_audio.load(Ordering::Relaxed);
            let mc = v.mic_enabled.load(Ordering::Relaxed);
            let aq = v.auto_quality.load(Ordering::Relaxed);
            let vo = v.view_only.load(Ordering::Relaxed);
            let os = v.capture_os_keys.load(Ordering::Relaxed);
            let sd = v.secure_desktop.load(Ordering::Relaxed);
            let mons = v.monitors.lock().unwrap().clone();
            let act = *v.active_monitor.lock().unwrap();
            let unread = v.chat_unread.load(Ordering::Relaxed);
            (
                v.remote_code.clone(),
                st,
                fps,
                ping,
                toast,
                cb,
                sa,
                mc,
                aq,
                vo,
                os,
                sd,
                mons,
                act,
                unread,
                tab.show_shortcuts_menu,
            )
        };

        if let ViewerStatus::Connected { host_name } = &status {
            self.config.update_peer_hostname(&remote_code, host_name);
        }

        egui::TopBottomPanel::top("viewer_toolbar")
            .frame(
                egui::Frame::none()
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::symmetric(12.0, 8.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    match &status {
                        ViewerStatus::Connecting => {
                            ui.spinner();
                            theme::status_pill(ui, "Conectando...", WARNING);
                        }
                        ViewerStatus::WaitingApproval { host_name } => {
                            ui.spinner();
                            theme::status_pill(
                                ui,
                                &format!("Esperando aprobación en {}...", host_name),
                                WARNING,
                            );
                        }
                        ViewerStatus::Connected { host_name } => {
                            theme::status_pill(ui, host_name, SUCCESS);
                            ui.label(
                                RichText::new(format!("{} FPS • {} ms", fps, ping))
                                    .size(11.5)
                                    .monospace()
                                    .color(TEXT_SECONDARY),
                            );
                            if secure_desktop_val {
                                theme::status_pill(ui, "UAC activo", WARNING);
                            }
                        }
                        ViewerStatus::Reconnecting { attempt, .. } => {
                            ui.spinner();
                            theme::status_pill(
                                ui,
                                &format!("Reconectando (#{})...", attempt),
                                WARNING,
                            );
                        }
                        ViewerStatus::Error(e) => {
                            theme::status_pill(ui, "Error", DANGER);
                            ui.label(RichText::new(e).size(12.0).color(DANGER));
                        }
                        ViewerStatus::Disconnected => {
                            theme::status_pill(ui, "Desconectado", TEXT_MUTED);
                        }
                    }

                    if let Some(t) = &toast_msg {
                        ui.label(RichText::new("•").color(TEXT_MUTED));
                        ui.label(RichText::new(t).size(11.5).strong().color(ACCENT_CYAN));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        if theme::button(ui, None, 30.0, "Desconectar", BtnVariant::Danger)
                            .clicked()
                        {
                            should_disconnect = true;
                        }

                        if theme::button(
                            ui,
                            None,
                            30.0,
                            if self.is_fullscreen { "Ventana" } else { "Full" },
                            BtnVariant::Secondary,
                        )
                        .clicked()
                        {
                            self.is_fullscreen = !self.is_fullscreen;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                                self.is_fullscreen,
                            ));
                        }

                        if theme::button(ui, None, 30.0, "Archivos", BtnVariant::Secondary)
                            .clicked()
                        {
                            pick_files = true;
                        }

                        let chat_btn = if unread > 0 {
                            format!("Chat ({})", unread)
                        } else {
                            "Chat".to_string()
                        };
                        if theme::button(
                            ui,
                            None,
                            30.0,
                            &chat_btn,
                            if self.show_chat_drawer || unread > 0 {
                                BtnVariant::Primary
                            } else {
                                BtnVariant::Secondary
                            },
                        )
                        .clicked()
                        {
                            self.show_chat_drawer = !self.show_chat_drawer;
                            if self.show_chat_drawer {
                                self.viewer_tabs[tab_idx]
                                    .session
                                    .chat_unread
                                    .store(0, Ordering::Relaxed);
                            }
                        }

                        if theme::button(
                            ui,
                            None,
                            30.0,
                            "Atajos ▾",
                            if show_shortcuts_val {
                                BtnVariant::Primary
                            } else {
                                BtnVariant::Secondary
                            },
                        )
                        .clicked()
                        {
                            self.viewer_tabs[tab_idx].show_shortcuts_menu = !show_shortcuts_val;
                        }

                        if theme::button(
                            ui,
                            None,
                            30.0,
                            if capture_os_val { "Teclas OS" } else { "Teclas: OFF" },
                            if capture_os_val {
                                BtnVariant::Secondary
                            } else {
                                BtnVariant::Ghost
                            },
                        )
                        .clicked()
                        {
                            self.viewer_tabs[tab_idx]
                                .session
                                .set_capture_os_keys(!capture_os_val);
                        }

                        if theme::button(
                            ui,
                            None,
                            30.0,
                            if mic_val { "Mic: ON" } else { "Mic" },
                            if mic_val {
                                BtnVariant::Primary
                            } else {
                                BtnVariant::Ghost
                            },
                        )
                        .clicked()
                        {
                            let next = !mic_val;
                            let v = &self.viewer_tabs[tab_idx].session;
                            v.mic_enabled.store(next, Ordering::Relaxed);
                            v.send(SessionMessage::SetAudioOptions {
                                system_audio: sys_audio_val,
                                mic_enabled: next,
                            });
                        }

                        if theme::button(
                            ui,
                            None,
                            30.0,
                            if sys_audio_val { "Audio: ON" } else { "Audio" },
                            if sys_audio_val {
                                BtnVariant::Secondary
                            } else {
                                BtnVariant::Ghost
                            },
                        )
                        .clicked()
                        {
                            let next = !sys_audio_val;
                            let v = &self.viewer_tabs[tab_idx].session;
                            v.system_audio.store(next, Ordering::Relaxed);
                            v.send(SessionMessage::SetAudioOptions {
                                system_audio: next,
                                mic_enabled: mic_val,
                            });
                        }

                        if theme::button(
                            ui,
                            None,
                            30.0,
                            if view_only_val { "Solo ver: ON" } else { "Solo ver" },
                            if view_only_val {
                                BtnVariant::Primary
                            } else {
                                BtnVariant::Ghost
                            },
                        )
                        .clicked()
                        {
                            self.viewer_tabs[tab_idx]
                                .session
                                .view_only
                                .store(!view_only_val, Ordering::Relaxed);
                        }

                        if monitors.len() > 1 {
                            let mut opts: Vec<String> = (0..monitors.len())
                                .map(|i| format!("M{}", i + 1))
                                .collect();
                            opts.push("Todos".to_string());
                            let opt_refs: Vec<&str> = opts.iter().map(|s| s.as_str()).collect();
                            let sel_idx = match active_mon {
                                Some(i) if i < monitors.len() => i,
                                _ => monitors.len(),
                            };
                            if let Some(idx) =
                                theme::segmented_control(ui, &opt_refs, sel_idx, 30.0)
                            {
                                let next_mon = if idx < monitors.len() { Some(idx) } else { None };
                                self.viewer_tabs[tab_idx].session.select_monitor(next_mon);
                            }
                        }

                        let sel = if auto_q_val {
                            0
                        } else if self.config.quality <= 50 {
                            1
                        } else if self.config.quality <= 75 {
                            2
                        } else {
                            3
                        };
                        if let Some(idx) = theme::segmented_control(
                            ui,
                            &["Auto", "Baja", "Media", "Alta"],
                            sel,
                            30.0,
                        ) {
                            if idx == 0 {
                                self.config.auto_quality = true;
                                self.config.save();
                                self.viewer_tabs[tab_idx]
                                    .session
                                    .auto_quality
                                    .store(true, Ordering::Relaxed);
                            } else {
                                self.config.auto_quality = false;
                                self.viewer_tabs[tab_idx]
                                    .session
                                    .auto_quality
                                    .store(false, Ordering::Relaxed);
                                new_quality = Some(match idx {
                                    1 => (45, 20),
                                    2 => (65, 24),
                                    _ => (85, 30),
                                });
                            }
                        }

                        let _ = cb_sync_val;
                    });
                });
            });

        if let Some((q, fps_val)) = new_quality {
            self.config.quality = q;
            self.config.max_fps = fps_val;
            self.config.save();
            self.viewer_tabs[tab_idx]
                .session
                .send(SessionMessage::SetQuality {
                    quality: q,
                    max_fps: fps_val,
                });
        }

        if pick_files {
            if let Some(paths) = rfd::FileDialog::new().pick_files() {
                for p in paths {
                    self.viewer_tabs[tab_idx]
                        .session
                        .send_file(p, FileTarget::Downloads);
                }
                self.show_transfers_drawer = true;
            }
        }

        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if !dropped.is_empty() {
            let screen_w = ctx.screen_rect().width().max(1.0);
            let px = ctx
                .input(|i| i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()))
                .map(|p| p.x / screen_w)
                .unwrap_or(0.2);
            let target = if px < 0.333 {
                FileTarget::Downloads
            } else if px < 0.666 {
                FileTarget::Desktop
            } else {
                FileTarget::Clipboard
            };
            for f in dropped {
                if let Some(path) = f.path {
                    if path.is_file() {
                        self.viewer_tabs[tab_idx].session.send_file(path, target);
                        self.show_transfers_drawer = true;
                    }
                }
            }
        }

        if self.show_transfers_drawer {
            self.render_transfers_drawer(ctx);
        }
        if self.show_chat_drawer {
            self.render_chat_drawer(ctx, Some(tab_idx));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Color32::BLACK))
            .show(ctx, |ui| {
                {
                    let tab = &mut self.viewer_tabs[tab_idx];
                    let fb = tab.session.framebuffer.lock().unwrap();
                    if fb.width > 0 && fb.height > 0 && fb.version != tab.last_fb_version {
                        let image =
                            ColorImage::from_rgba_unmultiplied([fb.width, fb.height], &fb.rgba);
                        match &mut tab.remote_texture {
                            Some(tex) => tex.set(image, TextureOptions::LINEAR),
                            None => {
                                tab.remote_texture = Some(ctx.load_texture(
                                    format!("remote_screen_{}", tab.id),
                                    image,
                                    TextureOptions::LINEAR,
                                ));
                            }
                        }
                        tab.last_fb_version = fb.version;
                    }
                }

                let tex_info = self.viewer_tabs[tab_idx]
                    .remote_texture
                    .as_ref()
                    .map(|t| (t.id(), t.size_vec2()));

                if let Some((tex_id, tex_size)) = tex_info {
                    let avail = ui.available_size();
                    let scale = (avail.x / tex_size.x).min(avail.y / tex_size.y).max(0.01);
                    let display_size = tex_size * scale;

                    let (rect, response) =
                        ui.allocate_exact_size(avail, egui::Sense::click_and_drag());
                    let img_rect = Rect::from_center_size(rect.center(), display_size);
                    ui.painter().image(
                        tex_id,
                        img_rect,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );

                    if !view_only_val {
                        self.forward_input(ctx, tab_idx, img_rect, &response);
                    }
                } else {
                    ui.centered_and_justified(|ui| match &status {
                        ViewerStatus::Connecting => {
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new("Estableciendo túnel cifrado E2E...")
                                        .size(16.0)
                                        .color(TEXT_SECONDARY),
                                );
                            });
                        }
                        ViewerStatus::WaitingApproval { host_name } => {
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new(format!(
                                        "Esperando aprobación en {}...",
                                        host_name
                                    ))
                                    .size(16.5)
                                    .strong()
                                    .color(WARNING),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(
                                        "Avisale a la otra persona que acepte la conexión en su pantalla.",
                                    )
                                    .size(13.0)
                                    .color(TEXT_SECONDARY),
                                );
                                ui.add_space(14.0);
                                if theme::button(
                                    ui,
                                    Some(140.0),
                                    36.0,
                                    "Cancelar",
                                    BtnVariant::Secondary,
                                )
                                .clicked()
                                {
                                    should_disconnect = true;
                                }
                            });
                        }
                        ViewerStatus::Reconnecting { attempt, reason } => {
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(format!(
                                        "Reconectando automáticamente (intento #{})...",
                                        attempt
                                    ))
                                    .size(15.5)
                                    .color(WARNING),
                                );
                                ui.label(RichText::new(reason).size(12.0).color(TEXT_SECONDARY));
                                ui.add_space(12.0);
                                if theme::button(
                                    ui,
                                    Some(140.0),
                                    36.0,
                                    "Cancelar",
                                    BtnVariant::Secondary,
                                )
                                .clicked()
                                {
                                    should_disconnect = true;
                                }
                            });
                        }
                        ViewerStatus::Error(e) => {
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new(e).size(15.5).color(DANGER));
                                ui.add_space(12.0);
                                if theme::button(
                                    ui,
                                    Some(160.0),
                                    38.0,
                                    "Cerrar pestaña",
                                    BtnVariant::Secondary,
                                )
                                .clicked()
                                {
                                    should_disconnect = true;
                                }
                            });
                        }
                        ViewerStatus::Disconnected => {
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("La sesión remota finalizó")
                                        .size(15.5)
                                        .color(TEXT_SECONDARY),
                                );
                                ui.add_space(12.0);
                                if theme::button(
                                    ui,
                                    Some(160.0),
                                    38.0,
                                    "Cerrar pestaña",
                                    BtnVariant::Secondary,
                                )
                                .clicked()
                                {
                                    should_disconnect = true;
                                }
                            });
                        }
                        ViewerStatus::Connected { .. } => {
                            ui.label(
                                RichText::new("Esperando imagen del equipo remoto...")
                                    .size(15.0)
                                    .color(TEXT_SECONDARY),
                            );
                        }
                    });
                }

                // UAC / Secure Desktop overlay when Windows blocks normal capture on the remote host
                if secure_desktop_val && matches!(status, ViewerStatus::Connected { .. }) {
                    let screen = ui.max_rect();
                    ui.painter().rect_filled(
                        screen,
                        0.0,
                        Color32::from_rgba_unmultiplied(10, 12, 17, 165),
                    );
                    let card = Rect::from_center_size(screen.center(), Vec2::new(450.0, 145.0));
                    ui.painter().rect(
                        card,
                        Rounding::same(14.0),
                        BG_SURFACE,
                        Stroke::new(1.5_f32, WARNING),
                    );
                    ui.painter().text(
                        egui::pos2(card.center().x, card.top() + 34.0),
                        Align2::CENTER_CENTER,
                        "Permisos UAC solicitados en el equipo remoto",
                        FontId::proportional(15.5),
                        WARNING,
                    );
                    ui.painter().text(
                        egui::pos2(card.center().x, card.top() + 68.0),
                        Align2::CENTER_CENTER,
                        "Windows mostró un cartel de permisos (Sí / No). Esperá a que la otra persona confirme.",
                        FontId::proportional(12.0),
                        TEXT_PRIMARY,
                    );
                    ui.painter().text(
                        egui::pos2(card.center().x, card.top() + 102.0),
                        Align2::CENTER_CENTER,
                        "Tip: instalá el Servicio Permanente en Ajustes del equipo remoto para controlar UAC.",
                        FontId::proportional(11.0),
                        TEXT_MUTED,
                    );
                }

                // Reconnecting overlay
                if let ViewerStatus::Reconnecting { attempt, reason } = &status {
                    if self.viewer_tabs[tab_idx].remote_texture.is_some() {
                        let screen = ui.max_rect();
                        ui.painter().rect_filled(
                            screen,
                            0.0,
                            Color32::from_rgba_unmultiplied(10, 12, 17, 175),
                        );
                        let card = Rect::from_center_size(screen.center(), Vec2::new(360.0, 120.0));
                        ui.painter().rect(
                            card,
                            Rounding::same(12.0),
                            BG_SURFACE,
                            Stroke::new(1.0_f32, BORDER_SUBTLE),
                        );
                        ui.painter().text(
                            egui::pos2(card.center().x, card.top() + 34.0),
                            Align2::CENTER_CENTER,
                            format!("Reconectando automáticamente (#{})...", attempt),
                            FontId::proportional(14.5),
                            WARNING,
                        );
                        ui.painter().text(
                            egui::pos2(card.center().x, card.top() + 60.0),
                            Align2::CENTER_CENTER,
                            reason,
                            FontId::proportional(12.0),
                            TEXT_SECONDARY,
                        );
                    }
                }

                // Floating OS Shortcuts palette
                if self.viewer_tabs[tab_idx].show_shortcuts_menu {
                    egui::Area::new(egui::Id::new("shortcuts_palette"))
                        .anchor(egui::Align2::RIGHT_TOP, Vec2::new(-16.0, 88.0))
                        .show(ctx, |ui| {
                            egui::Frame::none()
                                .fill(BG_SURFACE)
                                .rounding(Rounding::same(12.0))
                                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .inner_margin(Margin::same(14.0))
                                .show(ui, |ui| {
                                    ui.set_width(240.0);
                                    ui.label(
                                        RichText::new("Enviar atajo al equipo remoto")
                                            .size(12.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    ui.add_space(6.0);

                                    let shortcuts: &[(&str, &[u16])] = &[
                                        ("Win + R  (Ejecutar)", &[0x5B, 0x52]),
                                        ("Win + E  (Explorador)", &[0x5B, 0x45]),
                                        ("Win + D  (Escritorio)", &[0x5B, 0x44]),
                                        ("Win + Tab  (Vista tareas)", &[0x5B, 0x09]),
                                        ("Alt + Tab  (Cambiar app)", &[0x12, 0x09]),
                                        ("Shift + Tab  (Anterior)", &[0x10, 0x09]),
                                        ("Ctrl + Shift + Esc  (Tareas)", &[0x11, 0x10, 0x1B]),
                                        ("Tecla Win  (Inicio)", &[0x5B]),
                                        ("Win + L  (Bloquear PC)", &[0x5B, 0x4C]),
                                    ];

                                    for (label, vks) in shortcuts {
                                        if theme::button(
                                            ui,
                                            Some(236.0),
                                            30.0,
                                            label,
                                            BtnVariant::Secondary,
                                        )
                                        .clicked()
                                        {
                                            self.viewer_tabs[tab_idx].session.send(
                                                SessionMessage::KeyCombo { vks: vks.to_vec() },
                                            );
                                            self.viewer_tabs[tab_idx].show_shortcuts_menu = false;
                                        }
                                    }
                                    if theme::button(
                                        ui,
                                        Some(236.0),
                                        30.0,
                                        "Ctrl + Alt + Del (SAS)",
                                        BtnVariant::Danger,
                                    )
                                    .clicked()
                                    {
                                        self.viewer_tabs[tab_idx]
                                            .session
                                            .send(SessionMessage::SendCtrlAltDel);
                                        self.viewer_tabs[tab_idx].show_shortcuts_menu = false;
                                    }
                                });
                        });
                }

                // 3-Zone Drag & Drop Overlay (Descargas | Escritorio | Portapapeles)
                if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
                    let screen = ui.max_rect();
                    ui.painter().rect_filled(
                        screen,
                        0.0,
                        Color32::from_rgba_unmultiplied(10, 12, 17, 195),
                    );
                    let pointer_x = ctx
                        .input(|i| i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()))
                        .map(|p| (p.x - screen.left()) / screen.width().max(1.0))
                        .unwrap_or(0.5);
                    let active_zone = if pointer_x < 0.333 {
                        0
                    } else if pointer_x < 0.666 {
                        1
                    } else {
                        2
                    };
                    let zones = [
                        ("Descargas", "Guardar en Descargas\\LapiDesk"),
                        ("Escritorio", "Soltar directo en el Escritorio remoto"),
                        ("Portapapeles", "Listo para pegar con Ctrl+V"),
                    ];
                    let pad = 20.0;
                    let zw = (screen.width() - pad * 4.0) / 3.0;
                    let zh = (screen.height() - pad * 2.0).min(240.0);
                    let top = screen.center().y - zh * 0.5;
                    for (idx, (title, sub)) in zones.iter().enumerate() {
                        let zr = Rect::from_min_size(
                            egui::pos2(screen.left() + pad + idx as f32 * (zw + pad), top),
                            Vec2::new(zw, zh),
                        );
                        let is_act = idx == active_zone;
                        let fill = if is_act {
                            Color32::from_rgba_unmultiplied(59, 130, 246, 55)
                        } else {
                            Color32::from_rgba_unmultiplied(20, 24, 34, 220)
                        };
                        let stroke = if is_act {
                            Stroke::new(2.0_f32, ACCENT_CYAN)
                        } else {
                            Stroke::new(1.0_f32, BORDER_SUBTLE)
                        };
                        ui.painter().rect(zr, Rounding::same(14.0), fill, stroke);
                        ui.painter().text(
                            egui::pos2(zr.center().x, zr.center().y - 12.0),
                            Align2::CENTER_CENTER,
                            *title,
                            FontId::proportional(19.0),
                            if is_act { Color32::WHITE } else { TEXT_PRIMARY },
                        );
                        ui.painter().text(
                            egui::pos2(zr.center().x, zr.center().y + 16.0),
                            Align2::CENTER_CENTER,
                            *sub,
                            FontId::proportional(12.5),
                            TEXT_SECONDARY,
                        );
                    }
                }
            });

        if should_disconnect {
            self.close_viewer_tab(tab_idx, ctx);
        }
    }

    fn forward_input(
        &mut self,
        ctx: &egui::Context,
        tab_idx: usize,
        img_rect: Rect,
        response: &egui::Response,
    ) {
        let tab = &mut self.viewer_tabs[tab_idx];
        let v = &tab.session;

        if let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) {
            if img_rect.contains(pos) {
                let nx = ((pos.x - img_rect.left()) / img_rect.width()).clamp(0.0, 1.0);
                let ny = ((pos.y - img_rect.top()) / img_rect.height()).clamp(0.0, 1.0);
                let changed = match tab.last_mouse_norm {
                    Some((lx, ly)) => (lx - nx).abs() > 0.0005 || (ly - ny).abs() > 0.0005,
                    None => true,
                };
                if changed {
                    tab.last_mouse_norm = Some((nx, ny));
                    v.send(SessionMessage::MouseMove { x: nx, y: ny });
                }
            }
        }

        let events = ctx.input(|i| i.events.clone());
        let mods = ctx.input(|i| i.modifiers);
        let ui_wants_kb = ctx.wants_keyboard_input();

        if !ui_wants_kb {
            let ctrl_down = mods.ctrl || mods.command;
            if ctrl_down != tab.prev_ctrl {
                tab.prev_ctrl = ctrl_down;
                v.send(SessionMessage::KeyEvent {
                    vk: 0x11,
                    pressed: ctrl_down,
                });
            }
            if mods.shift != tab.prev_shift {
                tab.prev_shift = mods.shift;
                v.send(SessionMessage::KeyEvent {
                    vk: 0x10,
                    pressed: mods.shift,
                });
            }
            if mods.alt != tab.prev_alt {
                tab.prev_alt = mods.alt;
                v.send(SessionMessage::KeyEvent {
                    vk: 0x12,
                    pressed: mods.alt,
                });
            }
        }

        let pointer_in_canvas = response.hovered()
            || ctx
                .input(|i| i.pointer.interact_pos())
                .map(|p| img_rect.contains(p))
                .unwrap_or(false);

        let send_ctrl_shortcut = |vk: u16, prev_ctrl: bool| {
            if prev_ctrl {
                v.send(SessionMessage::KeyEvent { vk, pressed: true });
                v.send(SessionMessage::KeyEvent { vk, pressed: false });
            } else {
                v.send(SessionMessage::KeyCombo {
                    vks: vec![0x11, vk],
                });
            }
        };

        for ev in events {
            match ev {
                egui::Event::PointerButton {
                    button,
                    pressed,
                    pos,
                    ..
                } => {
                    if img_rect.contains(pos) || !pressed {
                        let mb = match button {
                            PointerButton::Primary => Some(MouseBtn::Left),
                            PointerButton::Secondary => Some(MouseBtn::Right),
                            PointerButton::Middle => Some(MouseBtn::Middle),
                            _ => None,
                        };
                        if let Some(b) = mb {
                            v.send(SessionMessage::MouseButton { button: b, pressed });
                        }
                    }
                }
                egui::Event::MouseWheel { delta, .. } => {
                    if pointer_in_canvas {
                        let dy = (delta.y * 40.0).round() as i32;
                        let dx = (delta.x * 40.0).round() as i32;
                        if dx != 0 || dy != 0 {
                            v.send(SessionMessage::MouseWheel {
                                delta_x: dx,
                                delta_y: dy,
                            });
                        }
                    }
                }
                egui::Event::Copy if !ui_wants_kb => {
                    send_ctrl_shortcut(0x43, tab.prev_ctrl); // Ctrl+C
                }
                egui::Event::Cut if !ui_wants_kb => {
                    send_ctrl_shortcut(0x58, tab.prev_ctrl); // Ctrl+X
                }
                egui::Event::Paste(_) if !ui_wants_kb => {
                    send_ctrl_shortcut(0x56, tab.prev_ctrl); // Ctrl+V
                }
                egui::Event::Text(text) if !ui_wants_kb => {
                    if !mods.ctrl && !mods.command && !mods.alt && !text.is_empty() {
                        v.send(SessionMessage::TextInput { text });
                    }
                }
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } if !ui_wants_kb => {
                    if let Some(vk) = egui_key_to_vk(key) {
                        let is_special = is_control_or_nav_key(key);
                        if is_special || modifiers.ctrl || modifiers.command || modifiers.alt {
                            v.send(SessionMessage::KeyEvent { vk, pressed });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn render_chat_drawer(&mut self, ctx: &egui::Context, viewer_tab_idx: Option<usize>) {
        egui::SidePanel::right("chat_panel")
            .exact_width(280.0)
            .frame(
                egui::Frame::none()
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::same(14.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Chat de sesión")
                            .size(14.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::button(ui, Some(28.0), 28.0, "✕", BtnVariant::Ghost).clicked() {
                            self.show_chat_drawer = false;
                        }
                    });
                });
                ui.add_space(8.0);

                let msgs: Vec<ChatEntry> = if let Some(idx) = viewer_tab_idx {
                    self.viewer_tabs
                        .get(idx)
                        .map(|t| {
                            t.session.chat_unread.store(0, Ordering::Relaxed);
                            t.session.chat_messages.lock().unwrap().clone()
                        })
                        .unwrap_or_default()
                } else {
                    self.host_shared.chat_unread.store(0, Ordering::Relaxed);
                    self.host_shared.chat_messages.lock().unwrap().clone()
                };

                let input_h = 40.0;
                let scroll_h = (ui.available_height() - input_h - 10.0).max(80.0);
                egui::ScrollArea::vertical()
                    .max_height(scroll_h)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        if msgs.is_empty() {
                            ui.label(
                                RichText::new("Escribí un mensaje para chatear con el otro equipo.")
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            for m in msgs {
                                let fill = if m.from_self {
                                    Color32::from_rgb(44, 44, 52)
                                } else {
                                    BG_SURFACE
                                };
                                egui::Frame::none()
                                    .fill(fill)
                                    .rounding(Rounding::same(8.0))
                                    .inner_margin(Margin::symmetric(10.0, 7.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(
                                            RichText::new(&m.sender)
                                                .size(10.5)
                                                .strong()
                                                .color(TEXT_MUTED),
                                        );
                                        ui.label(
                                            RichText::new(&m.text)
                                                .size(12.5)
                                                .color(TEXT_PRIMARY),
                                        );
                                    });
                                ui.add_space(6.0);
                            }
                        }
                    });

                ui.add_space(8.0);
                let w = ui.available_width();
                let btn_w = 64.0;
                let inp_w = (w - btn_w - 6.0).max(80.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let r = theme::text_input(
                        ui,
                        inp_w,
                        34.0,
                        &mut self.chat_input,
                        "Mensaje...",
                        false,
                        false,
                        12.5,
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if theme::button(ui, Some(btn_w), 34.0, "Enviar", BtnVariant::Primary).clicked()
                        || enter
                    {
                        let txt = std::mem::take(&mut self.chat_input);
                        if !txt.trim().is_empty() {
                            if let Some(idx) = viewer_tab_idx {
                                if let Some(t) = self.viewer_tabs.get(idx) {
                                    t.session.send_chat(txt);
                                }
                            } else {
                                self.host_shared.send_chat(txt);
                            }
                        }
                    }
                });
            });
    }

    fn render_transfers_drawer(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("transfers_panel")
            .exact_width(290.0)
            .frame(
                egui::Frame::none()
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::same(14.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Transferencias")
                            .size(14.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::button(ui, Some(28.0), 28.0, "✕", BtnVariant::Ghost).clicked() {
                            self.show_transfers_drawer = false;
                        }
                        if theme::button(ui, None, 28.0, "Carpeta", BtnVariant::Secondary).clicked()
                        {
                            let dir = AppConfig::downloads_dir();
                            let _ = std::process::Command::new("explorer").arg(dir).spawn();
                        }
                    });
                });
                ui.add_space(10.0);

                let items = self.transfers.lock().unwrap().clone();
                if items.is_empty() {
                    ui.label(
                        RichText::new("Sin transferencias todavía.")
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                } else {
                    // First-time connection approval card (only for unknown viewers; skipped for trusted/unattended)
                let pending_info = self
                    .host_shared
                    .pending_approval
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|p| (p.viewer_name.clone(), p.viewer_id.clone()));

                if let Some((v_name, _v_id)) = pending_info {
                    let w = ui.available_width();
                    egui::Frame::none()
                        .fill(Color32::from_rgb(36, 36, 42))
                        .rounding(Rounding::same(12.0))
                        .stroke(Stroke::new(1.0_f32, WARNING))
                        .inner_margin(Margin::same(14.0))
                        .show(ui, |ui| {
                            let iw = w - 28.0;
                            ui.set_width(iw);
                            ui.label(
                                RichText::new(format!("{} quiere conectarse a tu PC", v_name))
                                    .size(14.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Si elegís 'Confiar siempre', no volverá a pedir confirmación.",
                                )
                                .size(11.5)
                                .color(TEXT_SECONDARY),
                            );
                            ui.add_space(10.0);
                            let mut decision: Option<ApprovalDecision> = None;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if theme::button(
                                    ui,
                                    None,
                                    32.0,
                                    "Confiar siempre",
                                    BtnVariant::Primary,
                                )
                                .clicked()
                                {
                                    decision = Some(ApprovalDecision::AllowAndTrust);
                                }
                                if theme::button(
                                    ui,
                                    None,
                                    32.0,
                                    "Solo esta vez",
                                    BtnVariant::Secondary,
                                )
                                .clicked()
                                {
                                    decision = Some(ApprovalDecision::AllowOnce);
                                }
                                if theme::button(ui, None, 32.0, "Rechazar", BtnVariant::Danger)
                                    .clicked()
                                {
                                    decision = Some(ApprovalDecision::Reject);
                                }
                            });
                            if let Some(d) = decision {
                                if let Some(pending) =
                                    self.host_shared.pending_approval.lock().unwrap().take()
                                {
                                    let _ = pending.responder.send(d);
                                }
                            }
                        });
                    ui.add_space(12.0);
                }

                egui::ScrollArea::vertical().show(ui, |ui| {
                        for item in items {
                            egui::Frame::none()
                                .fill(BG_SURFACE)
                                .rounding(Rounding::same(9.0))
                                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .inner_margin(Margin::same(10.0))
                                .show(ui, |ui| {
                                    let dir_icon = match item.direction {
                                        TransferDirection::Upload => "↑",
                                        TransferDirection::Download => "↓",
                                    };
                                    ui.label(
                                        RichText::new(format!("{} {}", dir_icon, item.name))
                                            .strong()
                                            .size(12.5)
                                            .color(TEXT_PRIMARY),
                                    );
                                    let frac = if item.total_bytes > 0 {
                                        (item.done_bytes as f32 / item.total_bytes as f32)
                                            .clamp(0.0, 1.0)
                                    } else {
                                        1.0
                                    };
                                    ui.add(egui::ProgressBar::new(frac).show_percentage());
                                    let status_txt = match &item.status {
                                        TransferStatus::InProgress => format!(
                                            "{} / {}",
                                            format_bytes(item.done_bytes),
                                            format_bytes(item.total_bytes)
                                        ),
                                        TransferStatus::Completed => format!(
                                            "Completado ({})",
                                            format_bytes(item.total_bytes)
                                        ),
                                        TransferStatus::Failed(e) => format!("Error: {}", e),
                                    };
                                    ui.label(
                                        RichText::new(status_txt)
                                            .size(11.0)
                                            .color(TEXT_SECONDARY),
                                    );
                                });
                            ui.add_space(6.0);
                        }
                    });
                }
            });
    }
}

fn draw_hairline(ui: &mut Ui, width: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(width, 9.0), Sense::hover());
    ui.painter().line_segment(
        [
            egui::pos2(r.left(), r.center().y),
            egui::pos2(r.right(), r.center().y),
        ],
        Stroke::new(1.0_f32, BORDER_SUBTLE),
    );
}

fn is_control_or_nav_key(key: Key) -> bool {
    matches!(
        key,
        Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::Escape
            | Key::Tab
            | Key::Backspace
            | Key::Enter
            | Key::Insert
            | Key::Delete
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
            | Key::F1
            | Key::F2
            | Key::F3
            | Key::F4
            | Key::F5
            | Key::F6
            | Key::F7
            | Key::F8
            | Key::F9
            | Key::F10
            | Key::F11
            | Key::F12
    )
}

fn egui_key_to_vk(key: Key) -> Option<u16> {
    Some(match key {
        Key::A => 0x41,
        Key::B => 0x42,
        Key::C => 0x43,
        Key::D => 0x44,
        Key::E => 0x45,
        Key::F => 0x46,
        Key::G => 0x47,
        Key::H => 0x48,
        Key::I => 0x49,
        Key::J => 0x4A,
        Key::K => 0x4B,
        Key::L => 0x4C,
        Key::M => 0x4D,
        Key::N => 0x4E,
        Key::O => 0x4F,
        Key::P => 0x50,
        Key::Q => 0x51,
        Key::R => 0x52,
        Key::S => 0x53,
        Key::T => 0x54,
        Key::U => 0x55,
        Key::V => 0x56,
        Key::W => 0x57,
        Key::X => 0x58,
        Key::Y => 0x59,
        Key::Z => 0x5A,
        Key::Num0 => 0x30,
        Key::Num1 => 0x31,
        Key::Num2 => 0x32,
        Key::Num3 => 0x33,
        Key::Num4 => 0x34,
        Key::Num5 => 0x35,
        Key::Num6 => 0x36,
        Key::Num7 => 0x37,
        Key::Num8 => 0x38,
        Key::Num9 => 0x39,
        Key::Backspace => 0x08,
        Key::Tab => 0x09,
        Key::Enter => 0x0D,
        Key::Escape => 0x1B,
        Key::Space => 0x20,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::End => 0x23,
        Key::Home => 0x24,
        Key::ArrowLeft => 0x25,
        Key::ArrowUp => 0x26,
        Key::ArrowRight => 0x27,
        Key::ArrowDown => 0x28,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7A,
        Key::F12 => 0x7B,
        _ => return None,
    })
}
