use crate::clipboard;
use crate::config::{AppConfig, UnattendedConfig, DEFAULT_RELAY_ADDR};
use crate::elevate;
use crate::files::{TransferDirection, TransferList, TransferStatus};
use crate::host::{start_host, ApprovalDecision, HostHandle, HostShared, HostState};
use crate::notify::{UiNotifier, UiSignal};
use crate::updater::{self, UpdateState, CURRENT_VERSION, GITHUB_REPO};
use crate::viewer::{connect_viewer, ViewerSession, ViewerStatus};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use lapidesk_protocol::{
    format_bytes, format_code, generate_password, normalize_code, FileTarget, MouseBtn,
    SessionMessage, DEFAULT_RELAY_PORT,
};
use qrcode::render::svg;
use qrcode::QrCode;
use rand::Rng;
use rust_embed::RustEmbed;
use serde::Deserialize;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::sync::{broadcast, oneshot};
use tokio_tungstenite::tungstenite::Message;

#[derive(RustEmbed)]
#[folder = "web/"]
struct WebAssets;

pub struct ViewerTab {
    pub id: u64,
    pub title: String,
    pub session: ViewerSession,
    _relay_task: tokio::task::JoinHandle<()>,
}

pub struct AppCore {
    pub rt: Arc<Runtime>,
    pub ui: UiNotifier,
    pub config: AppConfig,
    pub host_password: String,
    pub host_shared: Arc<HostShared>,
    pub host_handle: Option<HostHandle>,
    pub service_installed: bool,
    pub service_running: bool,
    pub unattended_pass: String,
    pub local_relay_shutdown: Option<oneshot::Sender<()>>,
    pub local_relay_running: bool,
    pub viewer_tabs: Vec<ViewerTab>,
    pub active_tab_id: Option<u64>,
    pub next_tab_id: u64,
    pub transfers: TransferList,
    pub update_state: Arc<Mutex<UpdateState>>,
    pub toast: Option<(String, Instant)>,
    pub thumb_version: u64,
    pub video_tx: broadcast::Sender<Vec<u8>>,
    pub window_action_tx: std::sync::mpsc::Sender<WindowCmd>,
}

#[derive(Debug, Clone)]
pub enum WindowCmd {
    BringToFront,
    ToggleFullscreen,
    Quit,
}

impl AppCore {
    pub fn new(
        rt: Arc<Runtime>,
        ui: UiNotifier,
        window_action_tx: std::sync::mpsc::Sender<WindowCmd>,
    ) -> Self {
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
        let unattended_pass = unattended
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
        let (video_tx, _) = broadcast::channel::<Vec<u8>>(512);
        let update_state = Arc::new(Mutex::new(UpdateState::Idle));

        let mut core = Self {
            rt,
            ui,
            config,
            host_password,
            host_shared,
            host_handle: None,
            service_installed,
            service_running,
            unattended_pass,
            local_relay_shutdown: None,
            local_relay_running: false,
            viewer_tabs: Vec::new(),
            active_tab_id: None,
            next_tab_id: 1,
            transfers,
            update_state,
            toast: None,
            thumb_version: 1,
            video_tx,
            window_action_tx,
        };

        if !core.service_running {
            core.start_host_service();
        }
        updater::check_for_updates(Arc::clone(&core.update_state), core.ui.clone());
        core
    }

    pub fn web_share_url(&self) -> String {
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

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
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
        for t in &self.viewer_tabs {
            t.session.set_hook_active(self.active_tab_id == Some(t.id));
        }
    }

    pub fn start_host_service(&mut self) {
        self.stop_host_service();
        let _guard = self.rt.enter();
        *self.host_shared.password.lock().unwrap() = self.host_password.clone();
        let handle = start_host(
            self.config.relay_addr.trim().to_string(),
            self.config.host_code.clone(),
            Arc::clone(&self.host_shared),
            self.ui.clone(),
        );
        self.host_handle = Some(handle);
    }

    pub fn stop_host_service(&mut self) {
        if let Some(h) = self.host_handle.take() {
            h.stop();
        }
        *self.host_shared.state.lock().unwrap() = HostState::Stopped;
    }

    pub fn shutdown(&mut self) {
        self.stop_host_service();
        for t in self.viewer_tabs.drain(..) {
            t._relay_task.abort();
            t.session.disconnect();
        }
        if let Some(tx) = self.local_relay_shutdown.take() {
            let _ = tx.send(());
        }
    }

    pub fn handle_file_drop(&mut self, paths: Vec<PathBuf>, norm_x: f32) {
        let Some(active_id) = self.active_tab_id else {
            return;
        };
        let Some(tab) = self.viewer_tabs.iter().find(|t| t.id == active_id) else {
            return;
        };
        let target = if norm_x < 0.333 {
            FileTarget::Downloads
        } else if norm_x < 0.666 {
            FileTarget::Desktop
        } else {
            FileTarget::Clipboard
        };
        let mut count = 0usize;
        for p in paths {
            if p.is_file() {
                tab.session.send_file(p, target);
                count += 1;
            }
        }
        if count > 0 {
            let dest = match target {
                FileTarget::Downloads => "Descargas",
                FileTarget::Desktop => "Escritorio",
                FileTarget::Clipboard => "Portapapeles",
            };
            self.show_toast(format!("Enviando {} archivo(s) a {}", count, dest));
            self.ui.notify();
        }
    }

    pub fn snapshot_json(&mut self) -> String {
        // Sync rotated password from HostShared
        if !self.service_running {
            let shared_pw = self.host_shared.password.lock().unwrap().clone();
            if shared_pw != self.host_password && !shared_pw.is_empty() {
                self.host_password = shared_pw;
            }
        }

        // Update recent peer hostnames automatically on connect
        for tab in &mut self.viewer_tabs {
            let st = tab.session.status.lock().unwrap().clone();
            if let ViewerStatus::Connected { host_name } = st {
                if !host_name.is_empty() {
                    self.config
                        .update_peer_hostname(&tab.session.remote_code, &host_name);
                    tab.title = host_name;
                }
            }
        }

        let url = self.web_share_url();
        let qr_svg = QrCode::new(url.as_bytes())
            .map(|c| {
                c.render::<svg::Color>()
                    .min_dimensions(160, 160)
                    .dark_color(svg::Color("#0b0d14"))
                    .light_color(svg::Color("#ffffff"))
                    .quiet_zone(true)
                    .build()
            })
            .unwrap_or_default();

        let host_state_val = self.host_shared.state.lock().unwrap().clone();
        let (host_status, host_peer, host_error) = match &host_state_val {
            HostState::Online => ("online", None, None),
            HostState::Connecting => ("connecting", None, None),
            HostState::InSession { peer_info } => ("in_session", Some(peer_info.clone()), None),
            HostState::Stopped => ("stopped", None, None),
            HostState::Error(e) => ("error", None, Some(e.clone())),
        };

        let pending_approval = self
            .host_shared
            .pending_approval
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| {
                serde_json::json!({
                    "viewer_id": p.viewer_id,
                    "viewer_name": p.viewer_name,
                })
            });

        let host_chat: Vec<_> = self
            .host_shared
            .chat_messages
            .lock()
            .unwrap()
            .iter()
            .map(|m| {
                serde_json::json!({
                    "from_self": m.from_self,
                    "sender": m.sender,
                    "text": m.text,
                })
            })
            .collect();

        let recent_peers: Vec<_> = self
            .config
            .recent_peers
            .iter()
            .map(|p| {
                let has_thumb = AppConfig::peer_thumb_path(&p.code).exists();
                serde_json::json!({
                    "code": p.code,
                    "code_fmt": format_code(&p.code),
                    "label": p.label,
                    "online": self.host_shared.is_peer_online(&p.code),
                    "has_thumb": has_thumb,
                    "thumb_url": if has_thumb {
                        Some(format!("/thumb/{}.jpg?v={}", p.code, self.thumb_version))
                    } else {
                        None
                    },
                })
            })
            .collect();

        let transfers: Vec<_> = self
            .transfers
            .lock()
            .unwrap()
            .iter()
            .rev()
            .take(30)
            .map(|t| {
                let pct = if t.total_bytes > 0 {
                    ((t.done_bytes as f64 / t.total_bytes as f64) * 100.0).min(100.0)
                } else {
                    100.0
                };
                let (st_str, err_str) = match &t.status {
                    TransferStatus::InProgress => ("in_progress", None),
                    TransferStatus::Completed => ("done", None),
                    TransferStatus::Failed(e) => ("failed", Some(e.clone())),
                };
                serde_json::json!({
                    "id": t.id,
                    "name": t.name,
                    "direction": match t.direction {
                        TransferDirection::Upload => "sending",
                        TransferDirection::Download => "receiving",
                    },
                    "transferred": format_bytes(t.done_bytes),
                    "total": format_bytes(t.total_bytes),
                    "percent": pct,
                    "status": st_str,
                    "error": err_str,
                })
            })
            .collect();

        let upd_json = match self.update_state.lock().unwrap().clone() {
            UpdateState::Idle => serde_json::json!({ "status": "idle" }),
            UpdateState::Checking => serde_json::json!({ "status": "checking" }),
            UpdateState::UpToDate => serde_json::json!({ "status": "up_to_date" }),
            UpdateState::Available(info) => serde_json::json!({
                "status": "available",
                "version": info.version,
                "html_url": info.html_url,
                "has_binary": info.download_url.is_some(),
            }),
            UpdateState::Downloading(msg) => serde_json::json!({
                "status": "downloading",
                "message": msg,
            }),
            UpdateState::Error(e) => serde_json::json!({
                "status": "error",
                "message": e,
            }),
        };

        let tabs: Vec<_> = self
            .viewer_tabs
            .iter()
            .map(|t| {
                let st = t.session.status.lock().unwrap().clone();
                let (st_kind, st_detail, host_name) = match &st {
                    ViewerStatus::Connecting => ("connecting", String::new(), String::new()),
                    ViewerStatus::WaitingApproval { host_name } => {
                        ("waiting_approval", host_name.clone(), host_name.clone())
                    }
                    ViewerStatus::Connected { host_name } => {
                        ("connected", host_name.clone(), host_name.clone())
                    }
                    ViewerStatus::Reconnecting { attempt, reason } => (
                        "reconnecting",
                        format!("Intento #{}: {}", attempt, reason),
                        String::new(),
                    ),
                    ViewerStatus::Error(e) => ("error", e.clone(), String::new()),
                    ViewerStatus::Disconnected => ("disconnected", String::new(), String::new()),
                };
                let (sw, sh) = *t.session.screen_size.lock().unwrap();
                let mons = t.session.monitors.lock().unwrap().clone();
                let active_mon = *t.session.active_monitor.lock().unwrap();
                let toast = t
                    .session
                    .toast
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(|(m, ts)| (ts.elapsed() < Duration::from_secs(4)).then(|| m.clone()));
                let chat: Vec<_> = t
                    .session
                    .chat_messages
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|m| {
                        serde_json::json!({
                            "from_self": m.from_self,
                            "sender": m.sender,
                            "text": m.text,
                        })
                    })
                    .collect();

                serde_json::json!({
                    "id": t.id,
                    "title": if !host_name.is_empty() { host_name } else { t.title.clone() },
                    "remote_code": t.session.remote_code,
                    "remote_code_fmt": format_code(&t.session.remote_code),
                    "status": st_kind,
                    "status_detail": st_detail,
                    "fps": t.session.fps.load(Ordering::Relaxed),
                    "ping_ms": t.session.ping_ms.load(Ordering::Relaxed),
                    "screen_width": sw,
                    "screen_height": sh,
                    "secure_desktop": t.session.secure_desktop.load(Ordering::Relaxed),
                    "monitors": mons,
                    "active_monitor": active_mon,
                    "auto_quality": t.session.auto_quality.load(Ordering::Relaxed),
                    "quality": self.config.quality,
                    "view_only": t.session.view_only.load(Ordering::Relaxed),
                    "system_audio": t.session.system_audio.load(Ordering::Relaxed),
                    "mic_enabled": t.session.mic_enabled.load(Ordering::Relaxed),
                    "capture_os_keys": t.session.capture_os_keys.load(Ordering::Relaxed),
                    "chat": chat,
                    "chat_unread": t.session.chat_unread.load(Ordering::Relaxed),
                    "toast": toast,
                })
            })
            .collect();

        let toast_str = self
            .toast
            .as_ref()
            .and_then(|(m, t)| (t.elapsed() < Duration::from_secs(4)).then(|| m.clone()));

        let last_event = self.host_shared.last_event.lock().unwrap().clone();

        serde_json::json!({
            "type": "state",
            "version": CURRENT_VERSION,
            "github_repo": GITHUB_REPO,
            "host_code": self.config.host_code,
            "host_code_fmt": format_code(&self.config.host_code),
            "host_password": self.host_password,
            "web_url": url,
            "qr_svg": qr_svg,
            "host_status": host_status,
            "host_peer": host_peer,
            "host_error": host_error,
            "host_running": self.host_handle.is_some() || self.service_running,
            "last_event": last_event,
            "clipboard_sync": self.config.clipboard_sync,
            "host_mic_enabled": self.host_shared.host_mic_enabled.load(Ordering::Relaxed),
            "require_approval": self.config.require_approval,
            "trusted_count": self.config.trusted_viewers.len(),
            "auto_quality": self.config.auto_quality,
            "quality": self.config.quality,
            "service_installed": self.service_installed,
            "service_running": self.service_running,
            "unattended_pass": self.unattended_pass,
            "relay_addr": self.config.relay_addr,
            "default_relay": DEFAULT_RELAY_ADDR,
            "local_relay_running": self.local_relay_running,
            "recent_peers": recent_peers,
            "pending_approval": pending_approval,
            "host_chat": host_chat,
            "host_chat_unread": self.host_shared.chat_unread.load(Ordering::Relaxed),
            "transfers": transfers,
            "update": upd_json,
            "tabs": tabs,
            "active_tab_id": self.active_tab_id,
            "toast": toast_str,
        })
        .to_string()
    }

    pub fn handle_command(&mut self, cmd: UiCommand) {
        match cmd {
            UiCommand::HostToggle { enabled } => {
                if self.service_running {
                    self.show_toast("El servicio permanente está activo (administralo en Ajustes)");
                } else if enabled {
                    self.start_host_service();
                } else {
                    self.stop_host_service();
                }
            }
            UiCommand::HostRegenPass => {
                if !self.service_running {
                    self.host_password = generate_password();
                    *self.host_shared.password.lock().unwrap() = self.host_password.clone();
                    self.show_toast("Nueva contraseña generada");
                }
            }
            UiCommand::HostToggleClipboard { enabled } => {
                self.config.clipboard_sync = enabled;
                self.config.save();
                self.host_shared
                    .clipboard_sync
                    .store(enabled, Ordering::Relaxed);
            }
            UiCommand::HostToggleMic { enabled } => {
                self.host_shared
                    .host_mic_enabled
                    .store(enabled, Ordering::Relaxed);
            }
            UiCommand::HostToggleApproval { enabled } => {
                self.config.require_approval = enabled;
                self.config.save();
                self.host_shared
                    .require_approval
                    .store(enabled, Ordering::Relaxed);
            }
            UiCommand::HostRevokeTrusted => {
                self.config.trusted_viewers.clear();
                self.config.save();
                self.host_shared.trusted_viewers.lock().unwrap().clear();
                self.show_toast("Equipos de confianza eliminados");
            }
            UiCommand::HostApprove { decision } => {
                if let Some(pending) = self.host_shared.pending_approval.lock().unwrap().take() {
                    let dec = match decision.as_str() {
                        "allow_trust" => {
                            if !pending.viewer_id.is_empty() {
                                self.config.trust_viewer(&pending.viewer_id);
                            }
                            ApprovalDecision::AllowAndTrust
                        }
                        "allow_once" => ApprovalDecision::AllowOnce,
                        _ => ApprovalDecision::Reject,
                    };
                    let _ = pending.responder.send(dec);
                }
            }
            UiCommand::HostSendChat { text } => {
                self.host_shared.send_chat(text);
            }
            UiCommand::HostClearChatUnread => {
                self.host_shared.chat_unread.store(0, Ordering::Relaxed);
            }
            UiCommand::Connect { code, password } => {
                let norm = normalize_code(&code);
                if norm.len() < 4 {
                    self.show_toast("Ingresá un ID remoto válido");
                    self.ui.notify();
                    return;
                }
                if password.trim().is_empty() {
                    self.show_toast("Ingresá la contraseña del equipo remoto");
                    self.ui.notify();
                    return;
                }
                self.config.remember_peer(&norm, &format_code(&norm));
                self.sync_watch_peers();

                let initial_title = self
                    .config
                    .recent_peers
                    .iter()
                    .find(|p| p.code == norm)
                    .map(|p| p.label.clone())
                    .unwrap_or_else(|| format_code(&norm));

                let tab_id = self.next_tab_id;
                self.next_tab_id += 1;

                let _guard = self.rt.enter();
                let session = connect_viewer(
                    tab_id,
                    self.config.relay_addr.trim().to_string(),
                    self.config.host_code.clone(),
                    norm,
                    password.trim().to_string(),
                    self.config.clipboard_sync,
                    self.config.auto_quality,
                    self.config.quality,
                    self.config.max_fps,
                    Arc::clone(&self.transfers),
                    self.ui.clone(),
                );
                let mut rx = session.tile_tx.subscribe();
                let vid_tx = self.video_tx.clone();
                let relay_task = tokio::spawn(async move {
                    while let Ok(pkt) = rx.recv().await {
                        let _ = vid_tx.send(pkt);
                    }
                });

                self.viewer_tabs.push(ViewerTab {
                    id: tab_id,
                    title: initial_title,
                    session,
                    _relay_task: relay_task,
                });
                self.active_tab_id = Some(tab_id);
                self.sync_key_hooks();
            }
            UiCommand::SelectTab { tab_id } => {
                self.active_tab_id = tab_id;
                if let Some(id) = tab_id {
                    if let Some(tab) = self.viewer_tabs.iter().find(|t| t.id == id) {
                        tab.session.send(SessionMessage::RequestKeyFrame);
                    }
                }
                self.sync_key_hooks();
            }
            UiCommand::CloseTab { tab_id } => {
                if let Some(pos) = self.viewer_tabs.iter().position(|t| t.id == tab_id) {
                    let removed = self.viewer_tabs.remove(pos);
                    removed._relay_task.abort();
                    removed.session.disconnect();
                    if self.active_tab_id == Some(tab_id) {
                        self.active_tab_id = self
                            .viewer_tabs
                            .get(pos.saturating_sub(1))
                            .map(|t| t.id);
                    }
                    self.sync_key_hooks();
                }
            }
            UiCommand::RecentSave { code, label } => {
                let norm = normalize_code(&code);
                if norm.len() >= 4 {
                    let lbl = if label.trim().is_empty() {
                        format_code(&norm)
                    } else {
                        label.trim().to_string()
                    };
                    self.config.remember_peer(&norm, &lbl);
                    self.sync_watch_peers();
                    self.show_toast("Contacto guardado");
                }
            }
            UiCommand::RecentRename { code, label } => {
                self.config.rename_peer(&code, &label);
                self.show_toast("Alias actualizado");
            }
            UiCommand::RecentRemove { code } => {
                self.config.remove_peer(&code);
                let _ = std::fs::remove_file(AppConfig::peer_thumb_path(&code));
                self.sync_watch_peers();
            }
            UiCommand::SavePeerThumbnail { code, jpeg_b64 } => {
                let norm = normalize_code(&code);
                if norm.len() >= 4 && jpeg_b64.len() < 350_000 {
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(jpeg_b64.trim()) {
                        if bytes.len() > 200 && bytes.len() < 260_000 {
                            let path = AppConfig::peer_thumb_path(&norm);
                            if std::fs::write(&path, &bytes).is_ok() {
                                self.thumb_version = self.thumb_version.wrapping_add(1);
                            }
                        }
                    }
                }
            }
            UiCommand::SetDefaultQuality { mode } => {
                match mode.as_str() {
                    "auto" => self.config.auto_quality = true,
                    "low" => {
                        self.config.auto_quality = false;
                        self.config.quality = 45;
                        self.config.max_fps = 20;
                    }
                    "med" => {
                        self.config.auto_quality = false;
                        self.config.quality = 65;
                        self.config.max_fps = 24;
                    }
                    _ => {
                        self.config.auto_quality = false;
                        self.config.quality = 85;
                        self.config.max_fps = 30;
                    }
                }
                self.config.save();
            }
            UiCommand::ViewerMouseMove { tab_id, x, y } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    if !t.session.view_only.load(Ordering::Relaxed) {
                        t.session.send(SessionMessage::MouseMove { x, y });
                    }
                }
                return; // high-frequency, no full state broadcast needed
            }
            UiCommand::ViewerMouseBtn {
                tab_id,
                button,
                pressed,
            } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    if !t.session.view_only.load(Ordering::Relaxed) {
                        let b = match button.as_str() {
                            "right" => MouseBtn::Right,
                            "middle" => MouseBtn::Middle,
                            _ => MouseBtn::Left,
                        };
                        t.session
                            .send(SessionMessage::MouseButton { button: b, pressed });
                    }
                }
                return;
            }
            UiCommand::ViewerMouseWheel { tab_id, dx, dy } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    if !t.session.view_only.load(Ordering::Relaxed) {
                        t.session.send(SessionMessage::MouseWheel {
                            delta_x: dx,
                            delta_y: dy,
                        });
                    }
                }
                return;
            }
            UiCommand::ViewerKey {
                tab_id,
                vk,
                pressed,
            } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    if !t.session.view_only.load(Ordering::Relaxed) {
                        t.session.send(SessionMessage::KeyEvent { vk, pressed });
                    }
                }
                return;
            }
            UiCommand::ViewerKeyCombo { tab_id, vks } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    if !t.session.view_only.load(Ordering::Relaxed) {
                        t.session.send(SessionMessage::KeyCombo { vks });
                    }
                }
                return;
            }
            UiCommand::ViewerText { tab_id, text } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    if !t.session.view_only.load(Ordering::Relaxed) {
                        t.session.send(SessionMessage::TextInput { text });
                    }
                }
                return;
            }
            UiCommand::ViewerSelectMonitor { tab_id, index } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    t.session.select_monitor(index);
                }
            }
            UiCommand::ViewerSetQuality { tab_id, mode } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    if mode == "auto" {
                        self.config.auto_quality = true;
                        t.session.auto_quality.store(true, Ordering::Relaxed);
                    } else {
                        self.config.auto_quality = false;
                        t.session.auto_quality.store(false, Ordering::Relaxed);
                        let (q, fps) = match mode.as_str() {
                            "low" => (45, 20),
                            "med" => (65, 24),
                            _ => (85, 30),
                        };
                        self.config.quality = q;
                        self.config.max_fps = fps;
                        t.session.send(SessionMessage::SetQuality {
                            quality: q,
                            max_fps: fps,
                        });
                    }
                    self.config.save();
                }
            }
            UiCommand::ViewerToggleViewOnly { tab_id } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    let cur = t.session.view_only.load(Ordering::Relaxed);
                    t.session.view_only.store(!cur, Ordering::Relaxed);
                }
            }
            UiCommand::ViewerToggleAudio { tab_id } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    let next = !t.session.system_audio.load(Ordering::Relaxed);
                    t.session.system_audio.store(next, Ordering::Relaxed);
                    let mic = t.session.mic_enabled.load(Ordering::Relaxed);
                    t.session.send(SessionMessage::SetAudioOptions {
                        system_audio: next,
                        mic_enabled: mic,
                    });
                }
            }
            UiCommand::ViewerToggleMic { tab_id } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    let next = !t.session.mic_enabled.load(Ordering::Relaxed);
                    t.session.mic_enabled.store(next, Ordering::Relaxed);
                    let sys = t.session.system_audio.load(Ordering::Relaxed);
                    t.session.send(SessionMessage::SetAudioOptions {
                        system_audio: sys,
                        mic_enabled: next,
                    });
                }
            }
            UiCommand::ViewerToggleOsKeys { tab_id } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    let cur = t.session.capture_os_keys.load(Ordering::Relaxed);
                    t.session.set_capture_os_keys(!cur);
                }
            }
            UiCommand::ViewerSendCad { tab_id } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    t.session.send(SessionMessage::SendCtrlAltDel);
                }
            }
            UiCommand::ViewerSendChat { tab_id, text } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    t.session.send_chat(text);
                }
            }
            UiCommand::ViewerClearChatUnread { tab_id } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    t.session.chat_unread.store(0, Ordering::Relaxed);
                }
            }
            UiCommand::ViewerPickFiles { tab_id } => {
                if let Some(t) = self.viewer_tabs.iter().find(|t| t.id == tab_id) {
                    if let Some(paths) = rfd::FileDialog::new().pick_files() {
                        let count = paths.len();
                        for p in paths {
                            t.session.send_file(p, FileTarget::Downloads);
                        }
                        if count > 0 {
                            self.show_toast(format!("Enviando {} archivo(s)...", count));
                        }
                    }
                }
            }
            UiCommand::ServiceInstall { password } => {
                let pass = password.trim().to_string();
                if pass.len() < 4 {
                    self.show_toast("Usá una clave fija de al menos 4 caracteres");
                } else {
                    self.unattended_pass = pass.clone();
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
                            self.start_host_service();
                            self.show_toast(e);
                        }
                    }
                }
            }
            UiCommand::ServiceUninstall => match elevate::uninstall_windows_service() {
                Ok(m) => {
                    self.service_installed = elevate::is_service_installed();
                    self.service_running = elevate::is_service_running();
                    if !self.service_running {
                        self.host_password = generate_password();
                        self.start_host_service();
                    }
                    self.show_toast(m);
                }
                Err(e) => self.show_toast(e),
            },
            UiCommand::RelaySave { addr } => {
                let trimmed = addr.trim();
                if !trimmed.is_empty() {
                    self.config.relay_addr = trimmed.to_string();
                    self.config.save();
                    if self.host_handle.is_some() {
                        self.start_host_service();
                    }
                    self.show_toast("Servidor Relay actualizado");
                }
            }
            UiCommand::RelayReset => {
                self.config.relay_addr = DEFAULT_RELAY_ADDR.to_string();
                self.config.save();
                if self.host_handle.is_some() {
                    self.start_host_service();
                }
                self.show_toast("Servidor Relay restaurado");
            }
            UiCommand::LocalRelayToggle => {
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
                    self.show_toast(format!("Relay local activo en :{}", DEFAULT_RELAY_PORT));
                }
            }
            UiCommand::UpdateCheck => {
                updater::check_for_updates(Arc::clone(&self.update_state), self.ui.clone());
            }
            UiCommand::UpdateInstall => {
                let st = self.update_state.lock().unwrap().clone();
                if let UpdateState::Available(info) = st {
                    updater::download_and_install(
                        info,
                        Arc::clone(&self.update_state),
                        self.ui.clone(),
                    );
                }
            }
            UiCommand::OpenUrl { url } => {
                updater::open_url(&url);
            }
            UiCommand::OpenDownloads => {
                let dir = AppConfig::downloads_dir();
                let _ = std::process::Command::new("explorer").arg(dir).spawn();
            }
            UiCommand::CopyText { text, toast } => {
                let _ = clipboard::write_clipboard_text(&text);
                if let Some(msg) = toast {
                    self.show_toast(msg);
                }
            }
            UiCommand::ToggleFullscreen => {
                let _ = self.window_action_tx.send(WindowCmd::ToggleFullscreen);
            }
        }
        self.ui.notify();
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum UiCommand {
    HostToggle { enabled: bool },
    HostRegenPass,
    HostToggleClipboard { enabled: bool },
    HostToggleMic { enabled: bool },
    HostToggleApproval { enabled: bool },
    HostRevokeTrusted,
    HostApprove { decision: String },
    HostSendChat { text: String },
    HostClearChatUnread,
    Connect { code: String, password: String },
    SelectTab { tab_id: Option<u64> },
    CloseTab { tab_id: u64 },
    RecentSave { code: String, label: String },
    RecentRename { code: String, label: String },
    RecentRemove { code: String },
    SavePeerThumbnail { code: String, jpeg_b64: String },
    SetDefaultQuality { mode: String },
    ViewerMouseMove { tab_id: u64, x: f32, y: f32 },
    ViewerMouseBtn { tab_id: u64, button: String, pressed: bool },
    ViewerMouseWheel { tab_id: u64, dx: i32, dy: i32 },
    ViewerKey { tab_id: u64, vk: u16, pressed: bool },
    ViewerKeyCombo { tab_id: u64, vks: Vec<u16> },
    ViewerText { tab_id: u64, text: String },
    ViewerSelectMonitor { tab_id: u64, index: Option<usize> },
    ViewerSetQuality { tab_id: u64, mode: String },
    ViewerToggleViewOnly { tab_id: u64 },
    ViewerToggleAudio { tab_id: u64 },
    ViewerToggleMic { tab_id: u64 },
    ViewerToggleOsKeys { tab_id: u64 },
    ViewerSendCad { tab_id: u64 },
    ViewerSendChat { tab_id: u64, text: String },
    ViewerClearChatUnread { tab_id: u64 },
    ViewerPickFiles { tab_id: u64 },
    ServiceInstall { password: String },
    ServiceUninstall,
    RelaySave { addr: String },
    RelayReset,
    LocalRelayToggle,
    UpdateCheck,
    UpdateInstall,
    OpenUrl { url: String },
    OpenDownloads,
    CopyText { text: String, toast: Option<String> },
    ToggleFullscreen,
}

/// Starts the local loopback HTTP + WebSocket UI bridge on `127.0.0.1:0` and returns `(url, state_tx)`.
pub fn start_local_bridge(
    rt: &Arc<Runtime>,
    core: Arc<Mutex<AppCore>>,
    state_tx: broadcast::Sender<()>,
) -> (String, String) {
    let token: String = {
        let bytes: [u8; 16] = rand::thread_rng().gen();
        bytes.iter().map(|b| format!("{:02x}", b)).collect()
    };

    let std_listener =
        std::net::TcpListener::bind("127.0.0.1:0").expect("No se pudo abrir puerto local UI");
    std_listener
        .set_nonblocking(true)
        .expect("set_nonblocking");
    let addr: SocketAddr = std_listener.local_addr().unwrap();
    let url = format!("http://127.0.0.1:{}/?token={}", addr.port(), token);

    let token_c = token.clone();
    rt.spawn(async move {
        let listener = TcpListener::from_std(std_listener).unwrap();
        while let Ok((stream, _)) = listener.accept().await {
            let _ = stream.set_nodelay(true);
            let core_c = Arc::clone(&core);
            let st_c = state_tx.clone();
            let tok_c = token_c.clone();
            tokio::spawn(async move {
                handle_local_conn(stream, core_c, st_c, tok_c).await;
            });
        }
    });

    (url, token)
}

async fn handle_local_conn(
    mut stream: TcpStream,
    core: Arc<Mutex<AppCore>>,
    state_tx: broadcast::Sender<()>,
    expected_token: String,
) {
    let mut peek_buf = [0u8; 2048];
    let Ok(n) = stream.peek(&mut peek_buf).await else {
        return;
    };
    let head = String::from_utf8_lossy(&peek_buf[..n]);
    let first_line = head.lines().next().unwrap_or("");
    let path_and_query = first_line.split_whitespace().nth(1).unwrap_or("/");
    let (path, query) = match path_and_query.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path_and_query, ""),
    };

    let is_ws = head.to_ascii_lowercase().contains("upgrade: websocket");
    if is_ws && path == "/ws" {
        let has_valid_token = query
            .split('&')
            .any(|kv| kv == format!("token={}", expected_token));
        if !has_valid_token {
            return;
        }
        handle_ws(stream, core, state_tx).await;
        return;
    }

    // Consume HTTP request headers
    let mut req_buf = vec![0u8; n.max(1)];
    let _ = stream.read(&mut req_buf).await;

    // Serve cached peer desktop thumbnails from %APPDATA%/LapiDesk/.../thumbs/<code>.jpg
    if let Some(rest) = path.strip_prefix("/thumb/") {
        if let Some(code_part) = rest.strip_suffix(".jpg") {
            let clean: String = code_part
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            if !clean.is_empty() {
                if let Ok(bytes) = std::fs::read(AppConfig::peer_thumb_path(&clean)) {
                    let resp_head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    let _ = stream.write_all(resp_head.as_bytes()).await;
                    let _ = stream.write_all(&bytes).await;
                    return;
                }
            }
        }
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot Found")
            .await;
        return;
    }

    let asset_path = match path {
        "/" | "" => "index.html",
        p => p.trim_start_matches('/'),
    };

    if let Some(file) = WebAssets::get(asset_path) {
        let mime = if asset_path.ends_with(".html") {
            "text/html; charset=utf-8"
        } else if asset_path.ends_with(".css") {
            "text/css; charset=utf-8"
        } else if asset_path.ends_with(".js") {
            "application/javascript; charset=utf-8"
        } else if asset_path.ends_with(".png") {
            "image/png"
        } else if asset_path.ends_with(".svg") {
            "image/svg+xml"
        } else {
            "application/octet-stream"
        };
        let resp_head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            mime,
            file.data.len()
        );
        let _ = stream.write_all(resp_head.as_bytes()).await;
        let _ = stream.write_all(&file.data).await;
    } else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot Found")
            .await;
    }
}

async fn handle_ws(
    stream: TcpStream,
    core: Arc<Mutex<AppCore>>,
    state_tx: broadcast::Sender<()>,
) {
    let Ok(ws) = tokio_tungstenite::accept_async(stream).await else {
        return;
    };
    let (mut ws_tx, mut ws_rx) = ws.split();

    let mut state_rx = state_tx.subscribe();
    let mut video_rx = { core.lock().unwrap().video_tx.subscribe() };

    // Push initial state immediately
    let initial = { core.lock().unwrap().snapshot_json() };
    if ws_tx.send(Message::Text(initial)).await.is_err() {
        return;
    }

    let core_w = Arc::clone(&core);
    let mut writer_task = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(1200));
        loop {
            tokio::select! {
                res = state_rx.recv() => {
                    match res {
                        Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {
                            let snap = { core_w.lock().unwrap().snapshot_json() };
                            if ws_tx.send(Message::Text(snap)).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                res = video_rx.recv() => {
                    match res {
                        Ok(pkt) => {
                            if ws_tx.send(Message::Binary(pkt)).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = tick.tick() => {
                    // Periodic lightweight refresh for toasts/FPS/online dots
                    let snap = { core_w.lock().unwrap().snapshot_json() };
                    if ws_tx.send(Message::Text(snap)).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    let core_r = Arc::clone(&core);
    let mut reader_task = tokio::spawn(async move {
        while let Some(Ok(msg)) = ws_rx.next().await {
            if let Message::Text(txt) = msg {
                if let Ok(cmd) = serde_json::from_str::<UiCommand>(&txt) {
                    core_r.lock().unwrap().handle_command(cmd);
                }
            }
        }
    });

    tokio::select! {
        _ = &mut writer_task => { reader_task.abort(); }
        _ = &mut reader_task => { writer_task.abort(); }
    }
}

pub fn make_ui_notifier(
    state_tx: broadcast::Sender<()>,
    window_tx: std::sync::mpsc::Sender<WindowCmd>,
) -> UiNotifier {
    UiNotifier::new(move |sig| match sig {
        UiSignal::StateChanged => {
            let _ = state_tx.send(());
        }
        UiSignal::BringToFront => {
            let _ = window_tx.send(WindowCmd::BringToFront);
            let _ = state_tx.send(());
        }
    })
}
