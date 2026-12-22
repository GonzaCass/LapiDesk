use crate::{pair_with_host, RelayState};
use futures_util::{SinkExt, StreamExt};
use lapidesk_protocol::crypto::{compute_auth_proof, write_relay_msg};
use lapidesk_protocol::{
    normalize_code, EncryptedStream, MouseBtn, RelayResponse, Role, SessionMessage,
};
use serde::Deserialize;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;
use tracing::{info, warn};

const WEB_HTML: &str = include_str!("../ui/index.html");

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WebClientMsg {
    Auth {
        code: String,
        password: String,
        #[serde(default)]
        viewer_id: String,
    },
    MouseMove { x: f32, y: f32 },
    MouseBtn { button: String, pressed: bool },
    MouseWheel { dx: i32, dy: i32 },
    Key { vk: u16, pressed: bool },
    KeyCombo { vks: Vec<u16> },
    Text { text: String },
    SelectMonitor { index: Option<usize> },
    Clipboard { text: String },
    Chat { text: String },
}

/// Handles an incoming HTTP or WebSocket connection multiplexed on the relay port.
pub async fn handle_http_or_ws(
    mut stream: TcpStream,
    peer: SocketAddr,
    state: Arc<Mutex<RelayState>>,
) {
    // Peek up to 2 KB of HTTP request headers to decide between HTML page vs WebSocket upgrade
    let mut peek_buf = [0u8; 2048];
    let n = match stream.peek(&mut peek_buf).await {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let head = String::from_utf8_lossy(&peek_buf[..n]);
    let head_lower = head.to_ascii_lowercase();

    if head_lower.contains("upgrade: websocket") {
        handle_websocket(stream, peer, state).await;
    } else {
        // Serve the embedded LapiDesk Web Viewer HTML page
        let body = WEB_HTML.as_bytes();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        let _ = stream.write_all(body).await;
        let _ = stream.shutdown().await;
    }
}

async fn handle_websocket(
    stream: TcpStream,
    peer: SocketAddr,
    state: Arc<Mutex<RelayState>>,
) {
    let ws = match tokio_tungstenite::accept_async(stream).await {
        Ok(ws) => ws,
        Err(e) => {
            warn!("[{}] WebSocket handshake error: {}", peer, e);
            return;
        }
    };
    let (mut ws_tx, mut ws_rx) = ws.split();

    // 1. Wait for initial auth message
    let first = match tokio::time::timeout(std::time::Duration::from_secs(15), ws_rx.next()).await {
        Ok(Some(Ok(Message::Text(txt)))) => txt,
        _ => return,
    };
    let (code, password, viewer_id) = match serde_json::from_str::<WebClientMsg>(&first) {
        Ok(WebClientMsg::Auth {
            code,
            password,
            viewer_id,
        }) => (normalize_code(&code), password, viewer_id),
        _ => {
            let _ = ws_tx
                .send(Message::Text(
                    serde_json::json!({"type":"error","message":"Solicitud de autenticación inválida"}).to_string(),
                ))
                .await;
            return;
        }
    };

    // 2. Check brute-force rate limit per IP
    {
        let mut st = state.lock().await;
        if st.is_rate_limited(peer.ip()) {
            let _ = ws_tx
                .send(Message::Text(
                    serde_json::json!({"type":"error","message":"Demasiados intentos fallidos. Esperá 1 minuto."}).to_string(),
                ))
                .await;
            return;
        }
    }

    // 3. Pair with Host
    let mut host_stream = match pair_with_host(&code, &state).await {
        Ok(s) => s,
        Err(msg) => {
            state.lock().await.record_failure(peer.ip());
            let _ = ws_tx
                .send(Message::Text(
                    serde_json::json!({"type":"error","message": msg}).to_string(),
                ))
                .await;
            return;
        }
    };

    if write_relay_msg(&mut host_stream, &RelayResponse::SessionReady)
        .await
        .is_err()
    {
        return;
    }

    // 4. Perform E2E encrypted handshake + BLAKE3 password proof with the Host
    let mut enc = match EncryptedStream::handshake(host_stream, Role::Viewer).await {
        Ok(e) => e,
        Err(e) => {
            let _ = ws_tx
                .send(Message::Text(
                    serde_json::json!({"type":"error","message": format!("Handshake falló: {}", e)}).to_string(),
                ))
                .await;
            return;
        }
    };

    let (nonce, host_name, sw, sh) = match enc.recv::<SessionMessage>().await {
        Ok(SessionMessage::AuthChallenge {
            nonce,
            host_name,
            screen_width,
            screen_height,
        }) => (nonce, host_name, screen_width, screen_height),
        _ => return,
    };

    let proof = compute_auth_proof(&password, &nonce);
    let vid = if viewer_id.trim().is_empty() {
        format!("web-{}", peer.ip())
    } else {
        viewer_id
    };
    if enc
        .send(&SessionMessage::AuthResponse {
            proof,
            viewer_id: vid,
            viewer_name: "Navegador Web".to_string(),
        })
        .await
        .is_err()
    {
        return;
    }

    loop {
        match enc.recv::<SessionMessage>().await {
            Ok(SessionMessage::AuthPending { host_name: pending }) => {
                let _ = ws_tx
                    .send(Message::Text(
                        serde_json::json!({
                            "type": "waiting_approval",
                            "host_name": pending
                        })
                        .to_string(),
                    ))
                    .await;
            }
            Ok(SessionMessage::AuthResult { accepted: true, .. }) => break,
            Ok(SessionMessage::AuthResult {
                accepted: false,
                reason,
            }) => {
                state.lock().await.record_failure(peer.ip());
                let _ = ws_tx
                    .send(Message::Text(
                        serde_json::json!({"type":"error","message": reason.unwrap_or_else(|| "Contraseña incorrecta".to_string())}).to_string(),
                    ))
                    .await;
                return;
            }
            _ => return,
        }
    }

    info!("[{}] Visor Web conectado al host {} ({})", peer, code, host_name);
    let _ = ws_tx
        .send(Message::Text(
            serde_json::json!({
                "type": "connected",
                "host_name": host_name,
                "width": sw,
                "height": sh
            })
            .to_string(),
        ))
        .await;

    let (mut host_rx, mut host_tx) = enc.into_split();
    let _ = host_tx
        .send(&SessionMessage::SetQuality {
            quality: 60,
            max_fps: 20,
        })
        .await;

    // 5. Bidirectional bridge: two independent tasks so `host_rx.recv()` is NEVER cancelled mid-frame!
    let mut host_to_ws = tokio::spawn(async move {
        while let Ok(msg) = host_rx.recv::<SessionMessage>().await {
            match msg {
                SessionMessage::VideoFrame {
                    width,
                    height,
                    tiles,
                    ..
                } => {
                    for t in tiles {
                        let mut frame = Vec::with_capacity(9 + t.jpeg_data.len());
                        frame.push(1u8);
                        frame.extend_from_slice(&(width as u16).to_be_bytes());
                        frame.extend_from_slice(&(height as u16).to_be_bytes());
                        frame.extend_from_slice(&t.x.to_be_bytes());
                        frame.extend_from_slice(&t.y.to_be_bytes());
                        frame.extend_from_slice(&t.jpeg_data);
                        if ws_tx.send(Message::Binary(frame)).await.is_err() {
                            return;
                        }
                    }
                }
                SessionMessage::MonitorList {
                    monitors,
                    active_index,
                } => {
                    let txt = serde_json::json!({
                        "type": "monitors",
                        "monitors": monitors,
                        "active": active_index
                    })
                    .to_string();
                    if ws_tx.send(Message::Text(txt)).await.is_err() {
                        return;
                    }
                }
                SessionMessage::ClipboardText { text } => {
                    let txt = serde_json::json!({"type": "clipboard", "text": text}).to_string();
                    if ws_tx.send(Message::Text(txt)).await.is_err() {
                        return;
                    }
                }
                SessionMessage::ChatMessage { sender, text } => {
                    let txt = serde_json::json!({"type": "chat", "sender": sender, "text": text}).to_string();
                    if ws_tx.send(Message::Text(txt)).await.is_err() {
                        return;
                    }
                }
                SessionMessage::SecureDesktop { active } => {
                    let txt = serde_json::json!({"type": "secure_desktop", "active": active}).to_string();
                    if ws_tx.send(Message::Text(txt)).await.is_err() {
                        return;
                    }
                }
                SessionMessage::Disconnect => break,
                _ => {}
            }
        }
    });

    let mut ws_to_host = tokio::spawn(async move {
        while let Some(ws_msg) = ws_rx.next().await {
            match ws_msg {
                Ok(Message::Text(txt)) => {
                    if let Ok(cmd) = serde_json::from_str::<WebClientMsg>(&txt) {
                        let to_send = match cmd {
                            WebClientMsg::MouseMove { x, y } => {
                                Some(SessionMessage::MouseMove { x, y })
                            }
                            WebClientMsg::MouseBtn { button, pressed } => {
                                let b = match button.as_str() {
                                    "right" => MouseBtn::Right,
                                    "middle" => MouseBtn::Middle,
                                    _ => MouseBtn::Left,
                                };
                                Some(SessionMessage::MouseButton { button: b, pressed })
                            }
                            WebClientMsg::MouseWheel { dx, dy } => Some(
                                SessionMessage::MouseWheel {
                                    delta_x: dx,
                                    delta_y: dy,
                                },
                            ),
                            WebClientMsg::Key { vk, pressed } => {
                                Some(SessionMessage::KeyEvent { vk, pressed })
                            }
                            WebClientMsg::KeyCombo { vks } => {
                                Some(SessionMessage::KeyCombo { vks })
                            }
                            WebClientMsg::Text { text } => {
                                Some(SessionMessage::TextInput { text })
                            }
                            WebClientMsg::SelectMonitor { index } => {
                                Some(SessionMessage::SelectMonitor { index })
                            }
                            WebClientMsg::Clipboard { text } => {
                                Some(SessionMessage::ClipboardText { text })
                            }
                            WebClientMsg::Chat { text } => Some(SessionMessage::ChatMessage {
                                sender: "Web".to_string(),
                                text,
                            }),
                            WebClientMsg::Auth { .. } => None,
                        };
                        if let Some(m) = to_send {
                            if host_tx.send(&m).await.is_err() {
                                break;
                            }
                        }
                    }
                }
                Ok(Message::Close(_)) | Err(_) => {
                    let _ = host_tx.send(&SessionMessage::Disconnect).await;
                    break;
                }
                _ => {}
            }
        }
    });

    tokio::select! {
        _ = &mut host_to_ws => { ws_to_host.abort(); }
        _ = &mut ws_to_host => { host_to_ws.abort(); }
    }

    info!("[{}] Visor Web desconectado del host {}", peer, code);
}
