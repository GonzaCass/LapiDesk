mod web;

use lapidesk_protocol::crypto::{read_relay_msg, write_relay_msg};
use lapidesk_protocol::{normalize_code, RelayRequest, RelayResponse, PROTOCOL_VERSION};
use rand::Rng;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, Mutex};
use tracing::{info, warn};

pub(crate) struct RelayState {
    /// code -> channel used to notify the host's control connection of an incoming viewer token.
    hosts: HashMap<String, mpsc::Sender<String>>,
    /// token -> oneshot sender to deliver the Host's accepted data TcpStream to the waiting Viewer task.
    pending: HashMap<String, oneshot::Sender<TcpStream>>,
    /// Per-IP failed auth timestamps (brute-force protection).
    failures: HashMap<IpAddr, Vec<Instant>>,
}

impl RelayState {
    fn new() -> Self {
        Self {
            hosts: HashMap::new(),
            pending: HashMap::new(),
            failures: HashMap::new(),
        }
    }

    pub(crate) fn is_rate_limited(&mut self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let list = self.failures.entry(ip).or_default();
        list.retain(|&t| now.duration_since(t) < Duration::from_secs(60));
        list.len() >= 8
    }

    pub(crate) fn record_failure(&mut self, ip: IpAddr) {
        let now = Instant::now();
        let list = self.failures.entry(ip).or_default();
        list.retain(|&t| now.duration_since(t) < Duration::from_secs(60));
        list.push(now);
    }
}

fn generate_token() -> String {
    let mut rng = rand::thread_rng();
    let bytes: [u8; 16] = rng.gen();
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Pairs an incoming viewer (native or WebSocket) with the registered Host owning `code`.
pub(crate) async fn pair_with_host(
    code: &str,
    state: &Arc<Mutex<RelayState>>,
) -> Result<TcpStream, String> {
    let host_tx = {
        let st = state.lock().await;
        st.hosts.get(code).cloned()
    };

    let Some(host_tx) = host_tx else {
        return Err(format!(
            "No se encontró ningún equipo en línea con el ID {}",
            code
        ));
    };

    let token = generate_token();
    let (tx, rx) = oneshot::channel::<TcpStream>();
    {
        let mut st = state.lock().await;
        st.pending.insert(token.clone(), tx);
    }

    if host_tx.send(token.clone()).await.is_err() {
        let mut st = state.lock().await;
        st.pending.remove(&token);
        return Err("El equipo remoto se desconectó".to_string());
    }

    match tokio::time::timeout(Duration::from_secs(15), rx).await {
        Ok(Ok(s)) => Ok(s),
        _ => {
            let mut st = state.lock().await;
            st.pending.remove(&token);
            Err("El equipo remoto no respondió a tiempo".to_string())
        }
    }
}

/// Runs the LapiDesk relay server (multiplexing native binary sessions + HTTP/WebSocket Web Viewer).
pub async fn run_relay(
    listener: TcpListener,
    mut shutdown: Option<oneshot::Receiver<()>>,
) -> std::io::Result<()> {
    let state = Arc::new(Mutex::new(RelayState::new()));
    let local_addr = listener.local_addr()?;
    info!("LapiDesk Relay (+ Web Viewer) escuchando en {}", local_addr);

    loop {
        tokio::select! {
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, peer)) => {
                        let _ = stream.set_nodelay(true);
                        let state = Arc::clone(&state);
                        tokio::spawn(async move {
                            handle_connection(stream, peer, state).await;
                        });
                    }
                    Err(e) => {
                        warn!("Error aceptando conexión: {}", e);
                    }
                }
            }
            _ = async {
                if let Some(rx) = shutdown.as_mut() {
                    let _ = rx.await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                info!("Relay detenido.");
                break;
            }
        }
    }

    Ok(())
}

async fn handle_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    state: Arc<Mutex<RelayState>>,
) {
    // Peek first 4 bytes to multiplex HTTP/WebSocket browser traffic vs native LapiDesk binary protocol
    let mut prefix = [0u8; 4];
    match tokio::time::timeout(Duration::from_secs(15), stream.peek(&mut prefix)).await {
        Ok(Ok(n)) if n >= 3 => {
            if &prefix[..3] == b"GET" || &prefix[..4] == b"HEAD" || &prefix[..4] == b"POST" {
                web::handle_http_or_ws(stream, peer, state).await;
                return;
            }
        }
        _ => return,
    }

    let first_msg: RelayRequest = match tokio::time::timeout(
        Duration::from_secs(15),
        read_relay_msg(&mut stream),
    )
    .await
    {
        Ok(Ok(msg)) => msg,
        Ok(Err(e)) => {
            warn!("[{}] Error leyendo solicitud inicial: {}", peer, e);
            return;
        }
        Err(_) => {
            warn!("[{}] Timeout esperando solicitud inicial", peer);
            return;
        }
    };

    match first_msg {
        RelayRequest::RegisterHost { version, code } => {
            if version != PROTOCOL_VERSION {
                let _ = write_relay_msg(
                    &mut stream,
                    &RelayResponse::Error(format!(
                        "Versión de protocolo incompatible (cliente {}, servidor {})",
                        version, PROTOCOL_VERSION
                    )),
                )
                .await;
                return;
            }
            let norm = normalize_code(&code);
            if norm.len() < 4 || norm.len() > 16 {
                let _ = write_relay_msg(
                    &mut stream,
                    &RelayResponse::Error("Código inválido".to_string()),
                )
                .await;
                return;
            }
            handle_host_control(stream, peer, norm, state).await;
        }
        RelayRequest::ConnectHost { version, code } => {
            if version != PROTOCOL_VERSION {
                let _ = write_relay_msg(
                    &mut stream,
                    &RelayResponse::Error(format!(
                        "Versión de protocolo incompatible (cliente {}, servidor {})",
                        version, PROTOCOL_VERSION
                    )),
                )
                .await;
                return;
            }
            let norm = normalize_code(&code);
            handle_viewer(stream, peer, norm, state).await;
        }
        RelayRequest::AcceptSession { token } => {
            handle_host_accept(stream, peer, token, state).await;
        }
        RelayRequest::Ping => {
            let _ = write_relay_msg(&mut stream, &RelayResponse::Pong).await;
        }
        RelayRequest::QueryOnline { codes } => {
            let online_codes = {
                let st = state.lock().await;
                codes
                    .into_iter()
                    .take(32)
                    .map(|c| normalize_code(&c))
                    .filter(|c| st.hosts.contains_key(c))
                    .collect()
            };
            let _ = write_relay_msg(&mut stream, &RelayResponse::OnlineStatus { online_codes }).await;
        }
    }
}

async fn handle_host_control(
    mut stream: TcpStream,
    peer: SocketAddr,
    code: String,
    state: Arc<Mutex<RelayState>>,
) {
    let (tx, mut rx) = mpsc::channel::<String>(16);
    {
        let mut st = state.lock().await;
        st.hosts.insert(code.clone(), tx.clone());
    }

    if write_relay_msg(&mut stream, &RelayResponse::HostRegistered { code: code.clone() })
        .await
        .is_err()
    {
        let mut st = state.lock().await;
        if st.hosts.get(&code).map(|cur| cur.same_channel(&tx)).unwrap_or(false) {
            st.hosts.remove(&code);
        }
        return;
    }

    info!("[{}] Host registrado con código {}", peer, code);

    loop {
        tokio::select! {
            maybe_token = rx.recv() => {
                match maybe_token {
                    Some(token) => {
                        if write_relay_msg(&mut stream, &RelayResponse::IncomingSession { token }).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            read_res = tokio::time::timeout(Duration::from_secs(60), read_relay_msg::<_, RelayRequest>(&mut stream)) => {
                match read_res {
                    Ok(Ok(RelayRequest::Ping)) => {
                        if write_relay_msg(&mut stream, &RelayResponse::Pong).await.is_err() {
                            break;
                        }
                    }
                    Ok(Ok(RelayRequest::QueryOnline { codes })) => {
                        let online_codes = {
                            let st = state.lock().await;
                            codes
                                .into_iter()
                                .take(32)
                                .map(|c| normalize_code(&c))
                                .filter(|c| st.hosts.contains_key(c))
                                .collect()
                        };
                        if write_relay_msg(
                            &mut stream,
                            &RelayResponse::OnlineStatus { online_codes },
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(_)) | Err(_) => {
                        break;
                    }
                }
            }
        }
    }

    {
        let mut st = state.lock().await;
        if st.hosts.get(&code).map(|cur| cur.same_channel(&tx)).unwrap_or(false) {
            st.hosts.remove(&code);
        }
    }
    info!("[{}] Host {} desconectado", peer, code);
}

async fn handle_viewer(
    mut viewer_stream: TcpStream,
    peer: SocketAddr,
    code: String,
    state: Arc<Mutex<RelayState>>,
) {
    let mut host_stream = match pair_with_host(&code, &state).await {
        Ok(s) => s,
        Err(msg) => {
            let _ = write_relay_msg(&mut viewer_stream, &RelayResponse::Error(msg)).await;
            return;
        }
    };

    if write_relay_msg(&mut viewer_stream, &RelayResponse::SessionReady)
        .await
        .is_err()
    {
        return;
    }
    if write_relay_msg(&mut host_stream, &RelayResponse::SessionReady)
        .await
        .is_err()
    {
        return;
    }

    info!("[{}] Sesión emparejada con host {}", peer, code);
    let _ = tokio::io::copy_bidirectional(&mut viewer_stream, &mut host_stream).await;
    info!("[{}] Sesión finalizada con host {}", peer, code);
}

async fn handle_host_accept(
    host_stream: TcpStream,
    peer: SocketAddr,
    token: String,
    state: Arc<Mutex<RelayState>>,
) {
    let tx = {
        let mut st = state.lock().await;
        st.pending.remove(&token)
    };
    if let Some(tx) = tx {
        let _ = tx.send(host_stream);
    } else {
        warn!("[{}] Token de sesión desconocido o expirado", peer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lapidesk_protocol::{EncryptedStream, Role, SessionMessage};

    #[tokio::test]
    async fn test_relay_pairing_and_e2e_bridge() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_addr = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();

        let relay_task = tokio::spawn(async move {
            run_relay(listener, Some(shutdown_rx)).await.unwrap();
        });

        // 1. Host registers
        let mut host_ctrl = TcpStream::connect(relay_addr).await.unwrap();
        write_relay_msg(
            &mut host_ctrl,
            &RelayRequest::RegisterHost {
                version: PROTOCOL_VERSION,
                code: "123456789".to_string(),
            },
        )
        .await
        .unwrap();
        let resp: RelayResponse = read_relay_msg(&mut host_ctrl).await.unwrap();
        assert!(matches!(resp, RelayResponse::HostRegistered { code } if code == "123456789"));

        // 2. Viewer connects in parallel while Host accepts incoming session
        let host_handle = tokio::spawn(async move {
            let incoming: RelayResponse = read_relay_msg(&mut host_ctrl).await.unwrap();
            let token = match incoming {
                RelayResponse::IncomingSession { token } => token,
                other => panic!("unexpected: {:?}", other),
            };
            let mut data = TcpStream::connect(relay_addr).await.unwrap();
            write_relay_msg(&mut data, &RelayRequest::AcceptSession { token })
                .await
                .unwrap();
            let ready: RelayResponse = read_relay_msg(&mut data).await.unwrap();
            assert!(matches!(ready, RelayResponse::SessionReady));

            let mut enc = EncryptedStream::handshake(data, Role::Host).await.unwrap();
            enc.send(&SessionMessage::ClipboardText {
                text: "Copiado desde host".to_string(),
            })
            .await
            .unwrap();
        });

        let mut viewer = TcpStream::connect(relay_addr).await.unwrap();
        write_relay_msg(
            &mut viewer,
            &RelayRequest::ConnectHost {
                version: PROTOCOL_VERSION,
                code: "123 456 789".to_string(),
            },
        )
        .await
        .unwrap();
        let ready: RelayResponse = read_relay_msg(&mut viewer).await.unwrap();
        assert!(matches!(ready, RelayResponse::SessionReady));

        let mut enc = EncryptedStream::handshake(viewer, Role::Viewer)
            .await
            .unwrap();
        let msg: SessionMessage = enc.recv().await.unwrap();
        match msg {
            SessionMessage::ClipboardText { text } => assert_eq!(text, "Copiado desde host"),
            other => panic!("unexpected: {:?}", other),
        }

        host_handle.await.unwrap();
        let _ = shutdown_tx.send(());
        relay_task.await.unwrap();
    }
}
