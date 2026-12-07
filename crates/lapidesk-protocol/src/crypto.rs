use crate::messages::{MAX_FRAME_SIZE, MAX_RELAY_MSG_SIZE};
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use rand::rngs::OsRng;
use serde::{de::DeserializeOwned, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use x25519_dalek::{EphemeralSecret, PublicKey};

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Serialization(#[from] bincode::Error),
    #[error("Frame too large ({0} bytes)")]
    FrameTooLarge(usize),
    #[error("Encryption/decryption failed")]
    Crypto,
    #[error("Nonce counter overflow")]
    NonceOverflow,
    #[error("Connection closed")]
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Host,
    Viewer,
}

/// Writes an unencrypted length-prefixed relay control message.
pub async fn write_relay_msg<W, T>(writer: &mut W, msg: &T) -> Result<(), ProtocolError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let data = bincode::serialize(msg)?;
    if data.len() > MAX_RELAY_MSG_SIZE {
        return Err(ProtocolError::FrameTooLarge(data.len()));
    }
    let len = data.len() as u32;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&data).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads an unencrypted length-prefixed relay control message.
pub async fn read_relay_msg<R, T>(reader: &mut R) -> Result<T, ProtocolError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(ProtocolError::Closed);
        }
        Err(e) => return Err(ProtocolError::Io(e)),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_RELAY_MSG_SIZE {
        return Err(ProtocolError::FrameTooLarge(len));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    let msg = bincode::deserialize(&buf)?;
    Ok(msg)
}

/// Computes BLAKE3 proof for password authentication: `blake3("lapidesk-auth-v1" || nonce || password)`.
pub fn compute_auth_proof(password: &str, nonce: &[u8; 32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"lapidesk-auth-v1");
    hasher.update(nonce);
    hasher.update(password.as_bytes());
    *hasher.finalize().as_bytes()
}

/// Constant-time verification of the password proof.
pub fn verify_auth_proof(password: &str, nonce: &[u8; 32], proof: &[u8; 32]) -> bool {
    let expected = compute_auth_proof(password, nonce);
    let mut diff = 0u8;
    for (a, b) in expected.iter().zip(proof.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn make_nonce(counter: u64) -> Nonce {
    let mut bytes = [0u8; 12];
    bytes[4..12].copy_from_slice(&counter.to_le_bytes());
    *Nonce::from_slice(&bytes)
}

fn derive_directional_keys(shared_secret: &[u8; 32], role: Role) -> ([u8; 32], [u8; 32]) {
    let h2v = blake3::derive_key("lapidesk-v1 host-to-viewer", shared_secret);
    let v2h = blake3::derive_key("lapidesk-v1 viewer-to-host", shared_secret);
    match role {
        Role::Host => (h2v, v2h),   // (send_key, recv_key)
        Role::Viewer => (v2h, h2v), // (send_key, recv_key)
    }
}

/// End-to-end encrypted bidirectional stream over any async stream (plain TCP or TLS).
pub struct EncryptedStream<S> {
    stream: S,
    send_cipher: ChaCha20Poly1305,
    recv_cipher: ChaCha20Poly1305,
    send_counter: u64,
    recv_counter: u64,
}

impl<S> EncryptedStream<S>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    /// Performs an ephemeral X25519 key exchange over `stream` and establishes
    /// directional ChaCha20-Poly1305 ciphers.
    pub async fn handshake(mut stream: S, role: Role) -> Result<Self, ProtocolError> {
        let secret = EphemeralSecret::random_from_rng(OsRng);
        let public = PublicKey::from(&secret);

        let mut peer_pub_bytes = [0u8; 32];
        match role {
            Role::Host => {
                stream.write_all(public.as_bytes()).await?;
                stream.flush().await?;
                stream.read_exact(&mut peer_pub_bytes).await?;
            }
            Role::Viewer => {
                stream.read_exact(&mut peer_pub_bytes).await?;
                stream.write_all(public.as_bytes()).await?;
                stream.flush().await?;
            }
        }

        let peer_public = PublicKey::from(peer_pub_bytes);
        let shared = secret.diffie_hellman(&peer_public);
        let (send_key, recv_key) = derive_directional_keys(shared.as_bytes(), role);

        Ok(Self {
            stream,
            send_cipher: ChaCha20Poly1305::new((&send_key).into()),
            recv_cipher: ChaCha20Poly1305::new((&recv_key).into()),
            send_counter: 0,
            recv_counter: 0,
        })
    }

    pub async fn send<T: Serialize>(&mut self, msg: &T) -> Result<(), ProtocolError> {
        send_encrypted(
            &mut self.stream,
            &self.send_cipher,
            &mut self.send_counter,
            msg,
        )
        .await
    }

    pub async fn recv<T: DeserializeOwned>(&mut self) -> Result<T, ProtocolError> {
        recv_encrypted(&mut self.stream, &self.recv_cipher, &mut self.recv_counter).await
    }

    /// Splits into independent reader and writer halves for full-duplex async I/O.
    pub fn into_split(self) -> (EncryptedReader<S>, EncryptedWriter<S>) {
        let (read_half, write_half) = tokio::io::split(self.stream);
        (
            EncryptedReader {
                reader: read_half,
                cipher: self.recv_cipher,
                counter: self.recv_counter,
            },
            EncryptedWriter {
                writer: write_half,
                cipher: self.send_cipher,
                counter: self.send_counter,
            },
        )
    }
}

pub struct EncryptedReader<S> {
    reader: ReadHalf<S>,
    cipher: ChaCha20Poly1305,
    counter: u64,
}

impl<S: AsyncRead + Unpin> EncryptedReader<S> {
    pub async fn recv<T: DeserializeOwned>(&mut self) -> Result<T, ProtocolError> {
        recv_encrypted(&mut self.reader, &self.cipher, &mut self.counter).await
    }
}

pub struct EncryptedWriter<S> {
    writer: WriteHalf<S>,
    cipher: ChaCha20Poly1305,
    counter: u64,
}

impl<S: AsyncWrite + Unpin> EncryptedWriter<S> {
    pub async fn send<T: Serialize>(&mut self, msg: &T) -> Result<(), ProtocolError> {
        send_encrypted(&mut self.writer, &self.cipher, &mut self.counter, msg).await
    }
}

async fn send_encrypted<W, T>(
    writer: &mut W,
    cipher: &ChaCha20Poly1305,
    counter: &mut u64,
    msg: &T,
) -> Result<(), ProtocolError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let plaintext = bincode::serialize(msg)?;
    if plaintext.len() > MAX_FRAME_SIZE {
        return Err(ProtocolError::FrameTooLarge(plaintext.len()));
    }
    let nonce_val = *counter;
    *counter = counter.checked_add(1).ok_or(ProtocolError::NonceOverflow)?;
    let nonce = make_nonce(nonce_val);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_ref())
        .map_err(|_| ProtocolError::Crypto)?;
    let len = ciphertext.len() as u32;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&ciphertext).await?;
    writer.flush().await?;
    Ok(())
}

async fn recv_encrypted<R, T>(
    reader: &mut R,
    cipher: &ChaCha20Poly1305,
    counter: &mut u64,
) -> Result<T, ProtocolError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(ProtocolError::Closed);
        }
        Err(e) => return Err(ProtocolError::Io(e)),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    // Allow 16 bytes for Poly1305 tag overhead
    if len > MAX_FRAME_SIZE + 64 {
        return Err(ProtocolError::FrameTooLarge(len));
    }
    let mut ciphertext = vec![0u8; len];
    reader.read_exact(&mut ciphertext).await?;
    let nonce_val = *counter;
    *counter = counter.checked_add(1).ok_or(ProtocolError::NonceOverflow)?;
    let nonce = make_nonce(nonce_val);
    let plaintext = cipher
        .decrypt(&nonce, ciphertext.as_ref())
        .map_err(|_| ProtocolError::Crypto)?;
    let msg = bincode::deserialize(&plaintext)?;
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::SessionMessage;
    use tokio::net::{TcpListener, TcpStream};

    #[tokio::test]
    async fn test_e2e_encrypted_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let host_task = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut enc = EncryptedStream::handshake(sock, Role::Host).await.unwrap();
            enc.send(&SessionMessage::ClipboardText {
                text: "Hola LapiDesk 🚀".to_string(),
            })
            .await
            .unwrap();
            let reply: SessionMessage = enc.recv().await.unwrap();
            match reply {
                SessionMessage::Pong { timestamp_ms } => assert_eq!(timestamp_ms, 12345),
                other => panic!("unexpected: {:?}", other),
            }
        });

        let viewer_sock = TcpStream::connect(addr).await.unwrap();
        let mut enc = EncryptedStream::handshake(viewer_sock, Role::Viewer)
            .await
            .unwrap();
        let msg: SessionMessage = enc.recv().await.unwrap();
        match msg {
            SessionMessage::ClipboardText { text } => assert_eq!(text, "Hola LapiDesk 🚀"),
            other => panic!("unexpected: {:?}", other),
        }
        enc.send(&SessionMessage::Pong {
            timestamp_ms: 12345,
        })
        .await
        .unwrap();

        host_task.await.unwrap();
    }

    #[test]
    fn test_auth_proof() {
        let nonce = [42u8; 32];
        let proof = compute_auth_proof("123456", &nonce);
        assert!(verify_auth_proof("123456", &nonce, &proof));
        assert!(!verify_auth_proof("654321", &nonce, &proof));
    }
}
