use crate::audio::{self, AudioPlayer};
use crate::capture::{enumerate_monitors, resolve_capture_rect, screen_dimensions, ScreenCapturer};
use crate::clipboard::{self, ClipboardContent};
use crate::elevate;
use crate::files::{spawn_send_file, FileReceiver, TransferList, MAX_AUTO_CLIPBOARD_FILE_SIZE};
use crate::input;
use lapidesk_protocol::crypto::{read_relay_msg, verify_auth_proof, write_relay_msg};
use lapidesk_protocol::{
    connect_relay, generate_password, EncryptedStream, FileTarget, RelayRequest, RelayResponse,
    Role, SessionMessage, PROTOCOL_VERSION,
};
use rand::RngCore;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{info, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostState {
    Stopped,
    Connecting,
    Online,
    InSession { peer_info: String },
    Error(String),
}

pub struct HostShared {
    pub state: Mutex<HostState>,
    pub password: Mutex<String>,
    /// When true, rotates `password` automatically after a remote session disconnects.
    pub rotate_on_disconnect: AtomicBool,
    pub clipboard_sync: AtomicBool,
    pub host_mic_enabled: AtomicBool,
    pub last_event: Mutex<Option<String>>,
    pub transfers: TransferList,
}

impl HostShared {
    pub fn new(password: String, clipboard_sync: bool, transfers: TransferList) -> Self {
        Self {
            state: Mutex::new(HostState::Stopped),
            password: Mutex::new(password),
            rotate_on_disconnect: AtomicBool::new(true),
            clipboard_sync: AtomicBool::new(clipboard_sync),
            host_mic_enabled: AtomicBool::new(false),
            last_event: Mutex::new(None),
            transfers,
        }
    }

    pub fn set_state(&self, st: HostState, ctx: &egui::Context) {
        *self.state.lock().unwrap() = st;
        ctx.request_repaint();
    }

    pub fn set_event(&self, msg: impl Into<String>, ctx: &egui::Context) {
        *self.last_event.lock().unwrap() = Some(msg.into());
        ctx.request_repaint();
    }
}

pub struct HostHandle {
    stop_flag: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl HostHandle {
    pub fn stop(self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.task.abort();
    }
}

/// Runs the Host headlessly inside the active console session when launched by `LapiDeskService`
/// (`--host-daemon`). Reads `C:\ProgramData\LapiDesk\unattended.json` and stays online across
/// reboots, login screens, and UAC prompts.
pub fn run_headless_daemon() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("No se pudo iniciar el runtime async para el servicio");

    rt.block_on(async move {
        let dummy_ctx = egui::Context::default();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let transfers: TransferList = Arc::new(Mutex::new(Vec::new()));

        loop {
            let Some(cfg) = crate::config::UnattendedConfig::load() else {
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            };
            let shared = Arc::new(HostShared::new(
                cfg.fixed_password.clone(),
                true,
                Arc::clone(&transfers),
            ));
            // Permanent service keeps its fixed password across sessions
            shared.rotate_on_disconnect.store(false, Ordering::Relaxed);
            let _ = run_host_control(
                &cfg.relay_addr,
                &cfg.host_code,
                &shared,
                &stop_flag,
                &dummy_ctx,
            )
            .await;
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
}

/// Starts the background Host control loop that registers with the relay and accepts viewers.
pub fn start_host(
    relay_addr: String,
    host_code: String,
    shared: Arc<HostShared>,
    ctx: egui::Context,
) -> HostHandle {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop_flag);

    let task = tokio::spawn(async move {
        while !stop_clone.load(Ordering::SeqCst) {
            shared.set_state(HostState::Connecting, &ctx);
            match run_host_control(&relay_addr, &host_code, &shared, &stop_clone, &ctx).await {
                Ok(()) => break,
                Err(e) => {
                    if stop_clone.load(Ordering::SeqCst) {
                        break;
                    }
                    warn!("Conexión de host interrumpida: {}", e);
                    shared.set_state(HostState::Error(e), &ctx);
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            }
        }
        shared.set_state(HostState::Stopped, &ctx);
    });

    HostHandle { stop_flag, task }
}

async fn run_host_control(
    relay_addr: &str,
    host_code: &str,
    shared: &Arc<HostShared>,
    stop_flag: &Arc<AtomicBool>,
    ctx: &egui::Context,
) -> Result<(), String> {
    let mut stream = connect_relay(relay_addr).await?;

    write_relay_msg(
        &mut stream,
        &RelayRequest::RegisterHost {
            version: PROTOCOL_VERSION,
            code: host_code.to_string(),
        },
    )
    .await
    .map_err(|e| format!("Error registrando host: {}", e))?;

    let resp: RelayResponse = read_relay_msg(&mut stream)
        .await
        .map_err(|e| format!("Error leyendo respuesta del relay: {}", e))?;

    match resp {
        RelayResponse::HostRegistered { .. } => {
            shared.set_state(HostState::Online, ctx);
            info!("Host registrado en relay {}", relay_addr);
        }
        RelayResponse::Error(msg) => return Err(msg),
        other => return Err(format!("Respuesta inesperada del relay: {:?}", other)),
    }

    let mut ping_interval = tokio::time::interval(Duration::from_secs(20));
    ping_interval.tick().await;

    loop {
        if stop_flag.load(Ordering::SeqCst) {
            return Ok(());
        }

        tokio::select! {
            _ = ping_interval.tick() => {
                if write_relay_msg(&mut stream, &RelayRequest::Ping).await.is_err() {
                    return Err("Se perdió la conexión con el relay".to_string());
                }
            }
            msg_res = read_relay_msg::<_, RelayResponse>(&mut stream) => {
                match msg_res {
                    Ok(RelayResponse::IncomingSession { token }) => {
                        let relay = relay_addr.to_string();
                        let shared_c = Arc::clone(shared);
                        let ctx_c = ctx.clone();
                        tokio::spawn(async move {
                            if let Err(e) = handle_host_session(relay, token, shared_c.clone(), ctx_c.clone()).await {
                                warn!("Sesión host finalizada: {}", e);
                            }
                            shared_c.set_state(HostState::Online, &ctx_c);
                        });
                    }
                    Ok(RelayResponse::Pong) => {}
                    Ok(RelayResponse::Error(e)) => return Err(e),
                    Ok(_) => {}
                    Err(_) => return Err("Se perdió la conexión con el relay".to_string()),
                }
            }
        }
    }
}

async fn handle_host_session(
    relay_addr: String,
    token: String,
    shared: Arc<HostShared>,
    ctx: egui::Context,
) -> Result<(), String> {
    let mut data_stream = connect_relay(&relay_addr).await?;

    write_relay_msg(&mut data_stream, &RelayRequest::AcceptSession { token })
        .await
        .map_err(|e| e.to_string())?;

    let ready: RelayResponse = read_relay_msg(&mut data_stream)
        .await
        .map_err(|e| e.to_string())?;
    if !matches!(ready, RelayResponse::SessionReady) {
        return Err(format!("Relay no listo: {:?}", ready));
    }

    // E2E encrypted handshake
    let mut enc = EncryptedStream::handshake(data_stream, Role::Host)
        .await
        .map_err(|e| format!("Handshake cifrado falló: {}", e))?;

    // Password challenge-response
    let mut nonce = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let (sw, sh) = screen_dimensions();
    let host_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".to_string());

    enc.send(&SessionMessage::AuthChallenge {
        nonce,
        host_name,
        screen_width: sw,
        screen_height: sh,
    })
    .await
    .map_err(|e| e.to_string())?;

    let auth_resp: SessionMessage = enc.recv().await.map_err(|e| e.to_string())?;
    let proof = match auth_resp {
        SessionMessage::AuthResponse { proof } => proof,
        _ => return Err("Mensaje de autenticación inválido".to_string()),
    };

    let current_password = shared.password.lock().unwrap().clone();
    if !verify_auth_proof(&current_password, &nonce, &proof) {
        let _ = enc
            .send(&SessionMessage::AuthResult {
                accepted: false,
                reason: Some("Contraseña incorrecta".to_string()),
            })
            .await;
        shared.set_event("Intento de conexión rechazado (contraseña incorrecta)", &ctx);
        return Err("Contraseña incorrecta".to_string());
    }

    enc.send(&SessionMessage::AuthResult {
        accepted: true,
        reason: None,
    })
    .await
    .map_err(|e| e.to_string())?;

    shared.set_state(
        HostState::InSession {
            peer_info: "Sesión activa (cifrado E2E)".to_string(),
        },
        &ctx,
    );
    shared.set_event("Un equipo remoto se conectó a tu PC", &ctx);

    let (mut reader, mut writer) = enc.into_split();
    let (out_tx, mut out_rx) = mpsc::channel::<SessionMessage>(96);

    // Send monitor list & privilege capabilities immediately
    let initial_monitors = enumerate_monitors();
    let selected_monitor = Arc::new(Mutex::new(Some(0usize)));
    let active_region = Arc::new(Mutex::new(resolve_capture_rect(
        &initial_monitors,
        Some(0),
    )));
    let monitors_arc = Arc::new(Mutex::new(initial_monitors.clone()));

    let _ = out_tx
        .send(SessionMessage::MonitorList {
            monitors: initial_monitors,
            active_index: Some(0),
        })
        .await;

    let _ = out_tx
        .send(SessionMessage::HostPrivileges {
            is_elevated: elevate::is_elevated(),
            is_service: elevate::is_running_as_system() || elevate::is_service_installed(),
        })
        .await;

    let session_alive = Arc::new(AtomicBool::new(true));
    let quality = Arc::new(AtomicU8::new(65));
    let max_fps = Arc::new(AtomicU8::new(24));
    let force_keyframe = Arc::new(AtomicBool::new(true));
    let system_audio_enabled = Arc::new(AtomicBool::new(false));
    let last_remote_cb_hash = Arc::new(Mutex::new([0u8; 32]));

    // Start WASAPI Loopback system audio capture (Host -> Viewer)
    let _sys_audio_handle = audio::start_capture(
        true,
        Arc::clone(&system_audio_enabled),
        out_tx.clone(),
    );

    // Start Host microphone capture (Host -> Viewer, controlled by shared.host_mic_enabled)
    let mic_flag = Arc::new(AtomicBool::new(
        shared.host_mic_enabled.load(Ordering::Relaxed),
    ));
    let _host_mic_handle = audio::start_capture(false, Arc::clone(&mic_flag), out_tx.clone());

    // Start AudioPlayer on Host to hear Viewer's microphone when Viewer enables Mic
    let host_player = AudioPlayer::new();

    // 1. Writer task
    let alive_w = Arc::clone(&session_alive);
    let writer_task = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if writer.send(&msg).await.is_err() {
                alive_w.store(false, Ordering::SeqCst);
                break;
            }
        }
        alive_w.store(false, Ordering::SeqCst);
    });

    // 2. Multi-monitor screen capture & tile streaming task
    let alive_cap = Arc::clone(&session_alive);
    let q_cap = Arc::clone(&quality);
    let fps_cap = Arc::clone(&max_fps);
    let kf_cap = Arc::clone(&force_keyframe);
    let reg_cap = Arc::clone(&active_region);
    let tx_cap = out_tx.clone();
    let capture_task = tokio::task::spawn_blocking(move || {
        let mut capturer = ScreenCapturer::new();
        while alive_cap.load(Ordering::SeqCst) {
            let start = std::time::Instant::now();
            let q = q_cap.load(Ordering::Relaxed);
            let fps = fps_cap.load(Ordering::Relaxed).clamp(5, 60) as u64;
            let force = kf_cap.swap(false, Ordering::SeqCst);
            let (rx, ry, rw, rh) = *reg_cap.lock().unwrap();

            if let Ok((w, h, full_frame, tiles)) =
                capturer.capture_region_tiles(rx, ry, rw, rh, q, force)
            {
                if !tiles.is_empty() {
                    let msg = SessionMessage::VideoFrame {
                        width: w,
                        height: h,
                        full_frame,
                        tiles,
                    };
                    if full_frame {
                        if tx_cap.blocking_send(msg).is_err() {
                            break;
                        }
                    } else {
                        let _ = tx_cap.try_send(msg);
                    }
                }
            }

            let target = Duration::from_millis(1000 / fps);
            let elapsed = start.elapsed();
            if elapsed < target {
                std::thread::sleep(target - elapsed);
            }
        }
    });

    // 3. Local clipboard watcher & host mic sync task
    let alive_cb = Arc::clone(&session_alive);
    let shared_cb = Arc::clone(&shared);
    let tx_cb = out_tx.clone();
    let hash_cb = Arc::clone(&last_remote_cb_hash);
    let mic_flag_c = Arc::clone(&mic_flag);
    let cb_task = tokio::task::spawn_blocking(move || {
        let mut last_seq = clipboard::sequence_number();
        while alive_cb.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(300));
            mic_flag_c.store(
                shared_cb.host_mic_enabled.load(Ordering::Relaxed),
                Ordering::Relaxed,
            );
            if !shared_cb.clipboard_sync.load(Ordering::Relaxed) {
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
                                        Arc::clone(&shared_cb.transfers),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    // 4. Reader loop (Viewer -> Host)
    let mut file_rx = FileReceiver::new(Arc::clone(&shared.transfers));
    while session_alive.load(Ordering::SeqCst) {
        match reader.recv::<SessionMessage>().await {
            Ok(msg) => match msg {
                SessionMessage::MouseMove { x, y } => {
                    let (rx, ry, rw, rh) = *active_region.lock().unwrap();
                    input::move_mouse_in_region(x, y, rx, ry, rw, rh);
                }
                SessionMessage::MouseButton { button, pressed } => {
                    input::mouse_button(button, pressed)
                }
                SessionMessage::MouseWheel { delta_x, delta_y } => {
                    input::mouse_wheel(delta_x, delta_y)
                }
                SessionMessage::KeyEvent { vk, pressed } => input::key_event(vk, pressed),
                SessionMessage::KeyCombo { vks } => input::key_combo(&vks),
                SessionMessage::TextInput { text } => input::text_input(&text),
                SessionMessage::RequestKeyFrame => {
                    force_keyframe.store(true, Ordering::SeqCst);
                }
                SessionMessage::SetQuality {
                    quality: q,
                    max_fps: fps,
                } => {
                    quality.store(q.clamp(25, 95), Ordering::Relaxed);
                    max_fps.store(fps.clamp(5, 60), Ordering::Relaxed);
                    force_keyframe.store(true, Ordering::SeqCst);
                }
                SessionMessage::SelectMonitor { index } => {
                    let fresh = enumerate_monitors();
                    let rect = resolve_capture_rect(&fresh, index);
                    *monitors_arc.lock().unwrap() = fresh.clone();
                    *selected_monitor.lock().unwrap() = index;
                    *active_region.lock().unwrap() = rect;
                    force_keyframe.store(true, Ordering::SeqCst);
                    let _ = out_tx.try_send(SessionMessage::MonitorList {
                        monitors: fresh,
                        active_index: index,
                    });
                }
                SessionMessage::SetAudioOptions {
                    system_audio,
                    ..
                } => {
                    system_audio_enabled.store(system_audio, Ordering::Relaxed);
                }
                SessionMessage::AudioFrame {
                    is_system: false,
                    sample_rate,
                    predictor,
                    step_index,
                    sample_count,
                    adpcm_data,
                } => {
                    if let Some(player) = &host_player {
                        player.push_adpcm(
                            sample_rate,
                            predictor,
                            step_index,
                            sample_count,
                            &adpcm_data,
                        );
                    }
                }
                SessionMessage::SendCtrlAltDel => {
                    elevate::send_ctrl_alt_del();
                }
                SessionMessage::ClipboardText { text } => {
                    if shared.clipboard_sync.load(Ordering::Relaxed) {
                        let h = clipboard::content_hash(&ClipboardContent::Text(text.clone()));
                        *last_remote_cb_hash.lock().unwrap() = h;
                        let _ = clipboard::write_clipboard_text(&text);
                        shared.set_event("Texto recibido en el portapapeles", &ctx);
                    }
                }
                SessionMessage::ClipboardImage {
                    width,
                    height,
                    png_data,
                } => {
                    if shared.clipboard_sync.load(Ordering::Relaxed) {
                        let h = clipboard::content_hash(&ClipboardContent::Image {
                            width,
                            height,
                            png_data: png_data.clone(),
                        });
                        *last_remote_cb_hash.lock().unwrap() = h;
                        let _ = clipboard::write_clipboard_image_png(&png_data);
                        shared.set_event("Imagen recibida en el portapapeles", &ctx);
                    }
                }
                SessionMessage::FileTransferStart {
                    transfer_id,
                    name,
                    size,
                    target,
                } => {
                    file_rx.on_start(transfer_id, name, size, target);
                    ctx.request_repaint();
                }
                SessionMessage::FileTransferChunk {
                    transfer_id, data, ..
                } => {
                    file_rx.on_chunk(transfer_id, &data);
                    ctx.request_repaint();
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
                                shared.set_event(
                                    format!("Archivo listo para pegar (Ctrl+V): {}", fname),
                                    &ctx,
                                );
                            }
                            FileTarget::Desktop => {
                                shared.set_event(
                                    format!("Archivo guardado en Escritorio: {}", fname),
                                    &ctx,
                                );
                            }
                            FileTarget::Downloads => {
                                shared.set_event(
                                    format!("Archivo guardado en Descargas: {}", fname),
                                    &ctx,
                                );
                            }
                        }
                    }
                    ctx.request_repaint();
                }
                SessionMessage::FileTransferCancel {
                    transfer_id,
                    reason,
                } => {
                    file_rx.on_cancel(transfer_id, reason);
                    ctx.request_repaint();
                }
                SessionMessage::Ping { timestamp_ms } => {
                    let _ = out_tx.try_send(SessionMessage::Pong { timestamp_ms });
                }
                SessionMessage::Disconnect => break,
                _ => {}
            },
            Err(_) => break,
        }
    }

    session_alive.store(false, Ordering::SeqCst);
    drop(out_tx);
    writer_task.abort();
    let _ = capture_task.await;
    let _ = cb_task.await;

    // Auto-rotate temporary session password for security after disconnect
    if shared.rotate_on_disconnect.load(Ordering::Relaxed) {
        let new_pass = generate_password();
        *shared.password.lock().unwrap() = new_pass;
        shared.set_event(
            "Sesión finalizada — se generó una nueva clave por seguridad",
            &ctx,
        );
    } else {
        shared.set_event("El equipo remoto se desconectó", &ctx);
    }
    Ok(())
}
