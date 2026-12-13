use crate::audio::{self, AudioPlayer};
use crate::clipboard::{self, ClipboardContent};
use crate::files::{spawn_send_file, FileReceiver, TransferList, MAX_AUTO_CLIPBOARD_FILE_SIZE};
use crate::host::ChatEntry;
use crate::keyhook::OsKeyHook;
use crate::notify::UiNotifier;
use lapidesk_protocol::crypto::{compute_auth_proof, read_relay_msg, write_relay_msg};
use lapidesk_protocol::{
    connect_relay, EncryptedStream, FileTarget, MonitorInfo, RelayRequest, RelayResponse, Role,
    SessionMessage, PROTOCOL_VERSION,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewerStatus {
    Connecting,
    WaitingApproval { host_name: String },
    Connected { host_name: String },
    Reconnecting { attempt: u32, reason: String },
    Error(String),
    Disconnected,
}

/// Broadcasts raw binary JPEG tile packets `[1u8, w:u16be, h:u16be, x:u16be, y:u16be, jpeg...]`
/// directly to the local WebView2 `<canvas>` WebSocket without CPU RGBA decoding.
pub struct ViewerSession {
    pub tab_id: u64,
    pub remote_code: String,
    pub status: Arc<Mutex<ViewerStatus>>,
    pub tile_tx: broadcast::Sender<Vec<u8>>,
    pub screen_size: Arc<Mutex<(u32, u32)>>,
    pub monitors: Arc<Mutex<Vec<MonitorInfo>>>,
    pub active_monitor: Arc<Mutex<Option<usize>>>,
    pub host_privileges: Arc<Mutex<(bool, bool)>>,
    pub secure_desktop: Arc<AtomicBool>,
    pub out_tx: mpsc::Sender<SessionMessage>,
    pub clipboard_sync: Arc<AtomicBool>,
    pub system_audio: Arc<AtomicBool>,
    pub mic_enabled: Arc<AtomicBool>,
    pub auto_quality: Arc<AtomicBool>,
    pub view_only: Arc<AtomicBool>,
    pub capture_os_keys: Arc<AtomicBool>,
    pub fps: Arc<AtomicU32>,
    pub ping_ms: Arc<AtomicU32>,
    pub toast: Arc<Mutex<Option<(String, Instant)>>>,
    pub chat_messages: Arc<Mutex<Vec<ChatEntry>>>,
    pub chat_unread: Arc<AtomicU32>,
    pub transfers: TransferList,
    key_hook: OsKeyHook,
    alive: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl ViewerSession {
    pub fn send(&self, msg: SessionMessage) {
        let _ = self.out_tx.try_send(msg);
    }

    pub fn send_file(&self, path: PathBuf, target: FileTarget) {
        spawn_send_file(
            path,
            target,
            self.out_tx.clone(),
            Arc::clone(&self.transfers),
        );
    }

    pub fn select_monitor(&self, index: Option<usize>) {
        *self.active_monitor.lock().unwrap() = index;
        self.send(SessionMessage::SelectMonitor { index });
    }

    pub fn set_capture_os_keys(&self, enabled: bool) {
        self.capture_os_keys.store(enabled, Ordering::Relaxed);
        self.key_hook.set_enabled(enabled);
    }

    pub fn set_hook_active(&self, active: bool) {
        let want = active && self.capture_os_keys.load(Ordering::Relaxed);
        self.key_hook.set_enabled(want);
    }

    pub fn send_chat(&self, text: String) {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let sender = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Yo".to_string());
        self.send(SessionMessage::ChatMessage {
            sender: sender.clone(),
            text: trimmed.clone(),
        });
        self.chat_messages.lock().unwrap().push(ChatEntry {
            from_self: true,
            sender,
            text: trimmed,
        });
    }

    pub fn disconnect(self) {
        let _ = self.out_tx.try_send(SessionMessage::Disconnect);
        self.alive.store(false, Ordering::SeqCst);
        self.task.abort();
    }
}

#[allow(clippy::too_many_arguments)]
pub fn connect_viewer(
    tab_id: u64,
    relay_addr: String,
    local_viewer_id: String,
    remote_code: String,
    password: String,
    clipboard_sync_init: bool,
    auto_quality_init: bool,
    quality: u8,
    max_fps: u8,
    transfers: TransferList,
    ctx: UiNotifier,
) -> ViewerSession {
    let status = Arc::new(Mutex::new(ViewerStatus::Connecting));
    let (tile_tx, _) = broadcast::channel::<Vec<u8>>(512);
    let screen_size = Arc::new(Mutex::new((1920u32, 1080u32)));
    let monitors = Arc::new(Mutex::new(Vec::new()));
    let active_monitor = Arc::new(Mutex::new(Some(0)));
    let host_privileges = Arc::new(Mutex::new((false, false)));
    let secure_desktop = Arc::new(AtomicBool::new(false));
    let (out_tx, out_rx) = mpsc::channel::<SessionMessage>(128);
    let out_rx = Arc::new(tokio::sync::Mutex::new(out_rx));
    let clipboard_sync = Arc::new(AtomicBool::new(clipboard_sync_init));
    let system_audio = Arc::new(AtomicBool::new(false));
    let mic_enabled = Arc::new(AtomicBool::new(false));
    let auto_quality = Arc::new(AtomicBool::new(auto_quality_init));
    let view_only = Arc::new(AtomicBool::new(false));
    let capture_os_keys = Arc::new(AtomicBool::new(true));
    let fps = Arc::new(AtomicU32::new(0));
    let ping_ms = Arc::new(AtomicU32::new(0));
    let toast = Arc::new(Mutex::new(None));
    let chat_messages = Arc::new(Mutex::new(Vec::new()));
    let chat_unread = Arc::new(AtomicU32::new(0));
    let alive = Arc::new(AtomicBool::new(true));

    // Start low-level Windows OS shortcut hook (active when LapiDesk is focused & toggle is ON)
    let key_hook = OsKeyHook::start(out_tx.clone(), true);

    let code_c = remote_code.clone();
    let st_c = Arc::clone(&status);
    let tile_c = tile_tx.clone();
    let sz_c = Arc::clone(&screen_size);
    let mon_c = Arc::clone(&monitors);
    let act_c = Arc::clone(&active_monitor);
    let priv_c = Arc::clone(&host_privileges);
    let sec_c = Arc::clone(&secure_desktop);
    let cb_c = Arc::clone(&clipboard_sync);
    let sys_a_c = Arc::clone(&system_audio);
    let mic_c = Arc::clone(&mic_enabled);
    let auto_q_c = Arc::clone(&auto_quality);
    let fps_c = Arc::clone(&fps);
    let ping_c = Arc::clone(&ping_ms);
    let toast_c = Arc::clone(&toast);
    let chat_m_c = Arc::clone(&chat_messages);
    let chat_u_c = Arc::clone(&chat_unread);
    let tr_c = Arc::clone(&transfers);
    let alive_c = Arc::clone(&alive);
    let tx_c = out_tx.clone();

    let task = tokio::spawn(async move {
        let mut attempt: u32 = 0;
        let mut ever_connected = false;

        // Shared local audio player & mic across reconnects
        let player = AudioPlayer::new();
        let _viewer_mic = audio::start_capture(false, Arc::clone(&mic_c), tx_c.clone());

        while alive_c.load(Ordering::SeqCst) {
            let res = run_viewer_once(
                tab_id,
                &relay_addr,
                &local_viewer_id,
                &code_c,
                &password,
                quality,
                max_fps,
                &st_c,
                &tile_c,
                &sz_c,
                &mon_c,
                &act_c,
                &priv_c,
                &sec_c,
                &tx_c,
                &out_rx,
                &cb_c,
                &sys_a_c,
                &auto_q_c,
                &fps_c,
                &ping_c,
                &toast_c,
                &chat_m_c,
                &chat_u_c,
                &tr_c,
                &alive_c,
                &player,
                &ctx,
            )
            .await;

            if !alive_c.load(Ordering::SeqCst) {
                break;
            }

            match res {
                Ok(was_connected) => {
                    if was_connected {
                        ever_connected = true;
                    }
                    attempt += 1;
                    *st_c.lock().unwrap() = ViewerStatus::Reconnecting {
                        attempt,
                        reason: "Conexión interrumpida".to_string(),
                    };
                    ctx.notify();
                }
                Err(ViewerErr::FatalAuth(msg)) => {
                    *st_c.lock().unwrap() = ViewerStatus::Error(msg);
                    ctx.notify();
                    break;
                }
                Err(ViewerErr::Transient(msg)) => {
                    if !ever_connected && attempt >= 2 {
                        *st_c.lock().unwrap() = ViewerStatus::Error(msg);
                        ctx.notify();
                        break;
                    }
                    attempt += 1;
                    *st_c.lock().unwrap() = ViewerStatus::Reconnecting {
                        attempt,
                        reason: msg,
                    };
                    ctx.notify();
                }
            }

            // Wait 3s before reconnecting, draining stale queued UI messages
            for _ in 0..30 {
                if !alive_c.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(mut rx) = out_rx.try_lock() {
                    while rx.try_recv().is_ok() {}
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }

        alive_c.store(false, Ordering::SeqCst);
        if !matches!(*st_c.lock().unwrap(), ViewerStatus::Error(_)) {
            *st_c.lock().unwrap() = ViewerStatus::Disconnected;
        }
        ctx.notify();
    });

    ViewerSession {
        tab_id,
        remote_code,
        status,
        tile_tx,
        screen_size,
        monitors,
        active_monitor,
        host_privileges,
        secure_desktop,
        out_tx,
        clipboard_sync,
        system_audio,
        mic_enabled,
        auto_quality,
        view_only,
        capture_os_keys,
        fps,
        ping_ms,
        toast,
        chat_messages,
        chat_unread,
        transfers,
        key_hook,
        alive,
        task,
    }
}

enum ViewerErr {
    FatalAuth(String),
    Transient(String),
}

#[allow(clippy::too_many_arguments)]
async fn run_viewer_once(
    tab_id: u64,
    relay_addr: &str,
    local_viewer_id: &str,
    remote_code: &str,
    password: &str,
    quality: u8,
    max_fps: u8,
    status: &Arc<Mutex<ViewerStatus>>,
    tile_tx: &broadcast::Sender<Vec<u8>>,
    screen_size: &Arc<Mutex<(u32, u32)>>,
    monitors: &Arc<Mutex<Vec<MonitorInfo>>>,
    active_monitor: &Arc<Mutex<Option<usize>>>,
    host_privileges: &Arc<Mutex<(bool, bool)>>,
    secure_desktop: &Arc<AtomicBool>,
    out_tx: &mpsc::Sender<SessionMessage>,
    out_rx: &Arc<tokio::sync::Mutex<mpsc::Receiver<SessionMessage>>>,
    clipboard_sync: &Arc<AtomicBool>,
    system_audio: &Arc<AtomicBool>,
    auto_quality: &Arc<AtomicBool>,
    fps: &Arc<AtomicU32>,
    ping_ms: &Arc<AtomicU32>,
    toast: &Arc<Mutex<Option<(String, Instant)>>>,
    chat_messages: &Arc<Mutex<Vec<ChatEntry>>>,
    chat_unread: &Arc<AtomicU32>,
    transfers: &TransferList,
    alive: &Arc<AtomicBool>,
    player: &Option<AudioPlayer>,
    ctx: &UiNotifier,
) -> Result<bool, ViewerErr> {
    let mut stream = connect_relay(relay_addr)
        .await
        .map_err(ViewerErr::Transient)?;

    write_relay_msg(
        &mut stream,
        &RelayRequest::ConnectHost {
            version: PROTOCOL_VERSION,
            code: remote_code.to_string(),
        },
    )
    .await
    .map_err(|e| ViewerErr::Transient(e.to_string()))?;

    let resp: RelayResponse = read_relay_msg(&mut stream)
        .await
        .map_err(|e| ViewerErr::Transient(format!("Error del relay: {}", e)))?;

    match resp {
        RelayResponse::SessionReady => {}
        RelayResponse::Error(msg) => return Err(ViewerErr::Transient(msg)),
        other => {
            return Err(ViewerErr::Transient(format!(
                "Respuesta inesperada del relay: {:?}",
                other
            )))
        }
    }

    let mut enc = EncryptedStream::handshake(stream, Role::Viewer)
        .await
        .map_err(|e| ViewerErr::Transient(format!("Handshake cifrado falló: {}", e)))?;

    let challenge: SessionMessage = enc
        .recv()
        .await
        .map_err(|e| ViewerErr::Transient(e.to_string()))?;
    let (nonce, host_name) = match challenge {
        SessionMessage::AuthChallenge {
            nonce, host_name, ..
        } => (nonce, host_name),
        _ => {
            return Err(ViewerErr::Transient(
                "Protocolo inválido en autenticación".to_string(),
            ))
        }
    };

    let proof = compute_auth_proof(password, &nonce);
    let viewer_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "LapiDesk".to_string());
    enc.send(&SessionMessage::AuthResponse {
        proof,
        viewer_id: local_viewer_id.to_string(),
        viewer_name,
    })
    .await
    .map_err(|e| ViewerErr::Transient(e.to_string()))?;

    secure_desktop.store(false, Ordering::Relaxed);

    loop {
        let auth_msg: SessionMessage = enc
            .recv()
            .await
            .map_err(|e| ViewerErr::Transient(e.to_string()))?;
        match auth_msg {
            SessionMessage::AuthPending {
                host_name: pending_host,
            } => {
                *status.lock().unwrap() = ViewerStatus::WaitingApproval {
                    host_name: pending_host,
                };
                ctx.notify();
            }
            SessionMessage::AuthResult { accepted: true, .. } => break,
            SessionMessage::AuthResult {
                accepted: false,
                reason,
            } => {
                return Err(ViewerErr::FatalAuth(
                    reason.unwrap_or_else(|| "Contraseña incorrecta".to_string()),
                ));
            }
            _ => {
                return Err(ViewerErr::Transient(
                    "Respuesta de autenticación inválida".to_string(),
                ))
            }
        }
    }

    *status.lock().unwrap() = ViewerStatus::Connected {
        host_name: host_name.clone(),
    };
    ctx.notify();

    let (mut reader, mut writer) = enc.into_split();

    // Send initial quality & current audio preference
    let _ = out_tx
        .send(SessionMessage::SetQuality { quality, max_fps })
        .await;
    let _ = out_tx
        .send(SessionMessage::SetAudioOptions {
            system_audio: system_audio.load(Ordering::Relaxed),
            mic_enabled: false,
        })
        .await;

    let session_ok = Arc::new(AtomicBool::new(true));
    let last_remote_cb_hash = Arc::new(Mutex::new([0u8; 32]));
    let last_auto_tier = Arc::new(AtomicU8::new(255));

    // Ping task
    let ok_p = Arc::clone(&session_ok);
    let alive_p = Arc::clone(alive);
    let tx_p = out_tx.clone();
    let ping_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(3));
        while ok_p.load(Ordering::SeqCst) && alive_p.load(Ordering::SeqCst) {
            interval.tick().await;
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            if tx_p
                .send(SessionMessage::Ping {
                    timestamp_ms: now_ms,
                })
                .await
                .is_err()
            {
                break;
            }
        }
    });

    // Local clipboard watcher (Viewer -> Host)
    let ok_cb = Arc::clone(&session_ok);
    let alive_cb = Arc::clone(alive);
    let cb_sync = Arc::clone(clipboard_sync);
    let tx_cb = out_tx.clone();
    let hash_cb = Arc::clone(&last_remote_cb_hash);
    let tr_cb = Arc::clone(transfers);
    let toast_cb = Arc::clone(toast);
    let ctx_cb = ctx.clone();
    let cb_task = tokio::task::spawn_blocking(move || {
        let mut last_seq = clipboard::sequence_number();
        while ok_cb.load(Ordering::SeqCst) && alive_cb.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(350));
            if !cb_sync.load(Ordering::Relaxed) {
                continue;
            }
            let seq = clipboard::sequence_number();
            if seq == last_seq {
                continue;
            }
            last_seq = seq;

            if let Some(content) = clipboard::read_clipboard() {
                let h = clipboard::content_hash(&content);
                if *hash_cb.lock().unwrap() == h {
                    continue;
                }
                *hash_cb.lock().unwrap() = h;

                match content {
                    ClipboardContent::Text(text) => {
                        let _ = tx_cb.blocking_send(SessionMessage::ClipboardText { text });
                        *toast_cb.lock().unwrap() = Some((
                            "Portapapeles enviado al equipo remoto".to_string(),
                            Instant::now(),
                        ));
                        ctx_cb.notify();
                    }
                    ClipboardContent::Image {
                        width,
                        height,
                        png_data,
                    } => {
                        if png_data.len() < 16 * 1024 * 1024 {
                            let _ = tx_cb.blocking_send(SessionMessage::ClipboardImage {
                                width,
                                height,
                                png_data,
                            });
                            *toast_cb.lock().unwrap() = Some((
                                "Imagen enviada al portapapeles remoto".to_string(),
                                Instant::now(),
                            ));
                            ctx_cb.notify();
                        }
                    }
                    ClipboardContent::Files(paths) => {
                        for p in paths {
                            if let Ok(meta) = std::fs::metadata(&p) {
                                if meta.len() <= MAX_AUTO_CLIPBOARD_FILE_SIZE {
                                    spawn_send_file(
                                        p,
                                        FileTarget::Clipboard,
                                        tx_cb.clone(),
                                        Arc::clone(&tr_cb),
                                    );
                                    *toast_cb.lock().unwrap() = Some((
                                        "Enviando archivo copiado al equipo remoto...".to_string(),
                                        Instant::now(),
                                    ));
                                    ctx_cb.notify();
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    // Dedicated writer task so `reader.recv()` is NEVER cancelled mid-frame by `tokio::select!`
    let ok_w = Arc::clone(&session_ok);
    let alive_w = Arc::clone(alive);
    let rx_w = Arc::clone(out_rx);
    let writer_task = tokio::spawn(async move {
        let mut rx = rx_w.lock().await;
        while ok_w.load(Ordering::SeqCst) && alive_w.load(Ordering::SeqCst) {
            match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
                Ok(Some(msg)) => {
                    if writer.send(&msg).await.is_err() {
                        ok_w.store(false, Ordering::SeqCst);
                        break;
                    }
                }
                Ok(None) => {
                    ok_w.store(false, Ordering::SeqCst);
                    break;
                }
                Err(_) => {}
            }
        }
    });

    // Dedicated uninterrupted reader loop (Host -> Viewer)
    let mut file_rx = FileReceiver::new(Arc::clone(transfers));
    let mut frames_in_window = 0u32;
    let mut window_start = Instant::now();

    while alive.load(Ordering::SeqCst) && session_ok.load(Ordering::SeqCst) {
        match reader.recv::<SessionMessage>().await {
            Ok(msg) => match msg {
                SessionMessage::VideoFrame {
                    width,
                    height,
                    tiles,
                    ..
                } => {
                    *screen_size.lock().unwrap() = (width, height);
                    for t in tiles {
                        // Binary packet: [1u8, tab_id:u32be, w:u16be, h:u16be, x:u16be, y:u16be, jpeg...]
                        let mut pkt = Vec::with_capacity(13 + t.jpeg_data.len());
                        pkt.push(1u8);
                        pkt.extend_from_slice(&(tab_id as u32).to_be_bytes());
                        pkt.extend_from_slice(&(width as u16).to_be_bytes());
                        pkt.extend_from_slice(&(height as u16).to_be_bytes());
                        pkt.extend_from_slice(&t.x.to_be_bytes());
                        pkt.extend_from_slice(&t.y.to_be_bytes());
                        pkt.extend_from_slice(&t.jpeg_data);
                        let _ = tile_tx.send(pkt);
                    }
                    frames_in_window += 1;
                    let elapsed = window_start.elapsed();
                    if elapsed >= Duration::from_secs(1) {
                        fps.store(frames_in_window, Ordering::Relaxed);
                        frames_in_window = 0;
                        window_start = Instant::now();
                        ctx.notify();
                    }
                }
                SessionMessage::MonitorList {
                    monitors: list,
                    active_index,
                } => {
                    *monitors.lock().unwrap() = list;
                    *active_monitor.lock().unwrap() = active_index;
                    ctx.notify();
                }
                SessionMessage::HostPrivileges {
                    is_elevated,
                    is_service,
                } => {
                    *host_privileges.lock().unwrap() = (is_elevated, is_service);
                    ctx.notify();
                }
                SessionMessage::SecureDesktop { active } => {
                    secure_desktop.store(active, Ordering::Relaxed);
                    ctx.notify();
                }
                SessionMessage::AudioFrame {
                    is_system,
                    sample_rate,
                    predictor,
                    step_index,
                    sample_count,
                    adpcm_data,
                } => {
                    let allow = if is_system {
                        system_audio.load(Ordering::Relaxed)
                    } else {
                        true
                    };
                    if allow {
                        if let Some(p) = player {
                            p.push_adpcm(
                                sample_rate,
                                predictor,
                                step_index,
                                sample_count,
                                &adpcm_data,
                            );
                        }
                    }
                }
                SessionMessage::ClipboardText { text } => {
                    if clipboard_sync.load(Ordering::Relaxed) {
                        let h = clipboard::content_hash(&ClipboardContent::Text(text.clone()));
                        *last_remote_cb_hash.lock().unwrap() = h;
                        let _ = clipboard::write_clipboard_text(&text);
                        *toast.lock().unwrap() = Some((
                            "Texto copiado desde el equipo remoto".to_string(),
                            Instant::now(),
                        ));
                        ctx.notify();
                    }
                }
                SessionMessage::ClipboardImage {
                    width,
                    height,
                    png_data,
                } => {
                    if clipboard_sync.load(Ordering::Relaxed) {
                        let h = clipboard::content_hash(&ClipboardContent::Image {
                            width,
                            height,
                            png_data: png_data.clone(),
                        });
                        *last_remote_cb_hash.lock().unwrap() = h;
                        let _ = clipboard::write_clipboard_image_png(&png_data);
                        *toast.lock().unwrap() = Some((
                            "Imagen copiada desde el equipo remoto".to_string(),
                            Instant::now(),
                        ));
                        ctx.notify();
                    }
                }
                SessionMessage::FileTransferStart {
                    transfer_id,
                    name,
                    size,
                    target,
                } => {
                    file_rx.on_start(transfer_id, name, size, target);
                    ctx.notify();
                }
                SessionMessage::FileTransferChunk {
                    transfer_id, data, ..
                } => {
                    file_rx.on_chunk(transfer_id, &data);
                    ctx.notify();
                }
                SessionMessage::FileTransferEnd {
                    transfer_id,
                    blake3_hash,
                } => {
                    if let Ok((saved, target)) = file_rx.on_end(transfer_id, blake3_hash) {
                        let fname = saved.file_name().unwrap_or_default().to_string_lossy();
                        match target {
                            FileTarget::Clipboard => {
                                let h = clipboard::content_hash(&ClipboardContent::Files(vec![
                                    saved.clone(),
                                ]));
                                *last_remote_cb_hash.lock().unwrap() = h;
                                *toast.lock().unwrap() = Some((
                                    format!("Archivo listo para pegar (Ctrl+V): {}", fname),
                                    Instant::now(),
                                ));
                            }
                            FileTarget::Desktop => {
                                *toast.lock().unwrap() = Some((
                                    format!("Archivo guardado en Escritorio: {}", fname),
                                    Instant::now(),
                                ));
                            }
                            FileTarget::Downloads => {
                                *toast.lock().unwrap() = Some((
                                    format!("Archivo descargado: {}", fname),
                                    Instant::now(),
                                ));
                            }
                        }
                    }
                    ctx.notify();
                }
                SessionMessage::FileTransferCancel {
                    transfer_id,
                    reason,
                } => {
                    file_rx.on_cancel(transfer_id, reason);
                    ctx.notify();
                }
                SessionMessage::Pong { timestamp_ms } => {
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    let rtt = now_ms.saturating_sub(timestamp_ms) as u32;
                    ping_ms.store(rtt, Ordering::Relaxed);

                    if auto_quality.load(Ordering::Relaxed) {
                        let (tier, q, fps_v) = if rtt < 60 {
                            (2u8, 80u8, 28u8)
                        } else if rtt < 140 {
                            (1u8, 62u8, 22u8)
                        } else {
                            (0u8, 45u8, 16u8)
                        };
                        if last_auto_tier.swap(tier, Ordering::Relaxed) != tier {
                            let _ = out_tx.try_send(SessionMessage::SetQuality {
                                quality: q,
                                max_fps: fps_v,
                            });
                        }
                    }
                    ctx.notify();
                }
                SessionMessage::ChatMessage { sender, text } => {
                    chat_messages.lock().unwrap().push(ChatEntry {
                        from_self: false,
                        sender: sender.clone(),
                        text: text.clone(),
                    });
                    chat_unread.fetch_add(1, Ordering::Relaxed);
                    *toast.lock().unwrap() =
                        Some((format!("{}: {}", sender, text), Instant::now()));
                    ctx.notify();
                }
                SessionMessage::Disconnect => {
                    session_ok.store(false, Ordering::SeqCst);
                    break;
                }
                _ => {}
            },
            Err(_) => {
                session_ok.store(false, Ordering::SeqCst);
                break;
            }
        }
    }

    session_ok.store(false, Ordering::SeqCst);
    ping_task.abort();
    let _ = writer_task.await;
    let _ = cb_task.await;
    Ok(true)
}
