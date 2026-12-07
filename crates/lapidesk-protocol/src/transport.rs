use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use std::io;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

/// A stream connected to the LapiDesk relay — either plain TCP (LAN/local) or TLS over TCP
/// (e.g. Traefik TCP router on port 443 with SNI).
pub enum RelayStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for RelayStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match &mut *self {
            RelayStream::Plain(s) => Pin::new(s).poll_read(cx, buf),
            RelayStream::Tls(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for RelayStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match &mut *self {
            RelayStream::Plain(s) => Pin::new(s).poll_write(cx, buf),
            RelayStream::Tls(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut *self {
            RelayStream::Plain(s) => Pin::new(s).poll_flush(cx),
            RelayStream::Tls(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut *self {
            RelayStream::Plain(s) => Pin::new(s).poll_shutdown(cx),
            RelayStream::Tls(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

fn tls_client_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    Arc::clone(CONFIG.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let cfg = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        Arc::new(cfg)
    }))
}

/// Parses a relay address and connects via TLS (with SNI) or plain TCP.
///
/// Rules:
/// - `tls://host[:port]` -> TLS (default port 443)
/// - `tcp://host[:port]` -> plain TCP (default port 7878)
/// - `domain.com` or `domain.com:443` -> TLS (default port 443)
/// - `127.0.0.1:7878` / `192.168.x.x:7878` / `localhost:7878` -> plain TCP
pub async fn connect_relay(raw_addr: &str) -> Result<RelayStream, String> {
    let trimmed = raw_addr.trim();
    if trimmed.is_empty() {
        return Err("Dirección de relay vacía".to_string());
    }

    let (force_mode, rest) = if let Some(r) = trimmed.strip_prefix("tls://") {
        (Some(true), r)
    } else if let Some(r) = trimmed.strip_prefix("tcp://") {
        (Some(false), r)
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        (Some(true), r)
    } else {
        (None, trimmed)
    };

    let rest = rest.trim_end_matches('/');
    let (host, port_opt) = match rest.rsplit_once(':') {
        Some((h, p)) if !h.contains(']') => match p.parse::<u16>() {
            Ok(port) => (h.to_string(), Some(port)),
            Err(_) => (rest.to_string(), None),
        },
        _ => (rest.to_string(), None),
    };

    let is_ip_or_local = host.parse::<IpAddr>().is_ok() || host.eq_ignore_ascii_case("localhost");
    let use_tls = match force_mode {
        Some(v) => v,
        None => port_opt == Some(443) || !is_ip_or_local,
    };
    let port = port_opt.unwrap_or(if use_tls { 443 } else { 7878 });
    let target = format!("{}:{}", host, port);

    let tcp = TcpStream::connect(&target)
        .await
        .map_err(|e| format!("No se pudo conectar al relay ({}): {}", target, e))?;
    let _ = tcp.set_nodelay(true);

    if use_tls {
        let server_name = ServerName::try_from(host.clone())
            .map_err(|_| format!("Nombre de host TLS inválido: {}", host))?;
        let connector = TlsConnector::from(tls_client_config());
        let tls = connector
            .connect(server_name, tcp)
            .await
            .map_err(|e| format!("Error TLS conectando a {}: {}", target, e))?;
        Ok(RelayStream::Tls(Box::new(tls)))
    } else {
        Ok(RelayStream::Plain(tcp))
    }
}
