use crate::clipboard;
use crate::config::AppConfig;
use lapidesk_protocol::{FileTarget, SessionMessage};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub const FILE_CHUNK_SIZE: usize = 256 * 1024;
/// Automatically sync files copied via Ctrl+C up to 50 MB.
pub const MAX_AUTO_CLIPBOARD_FILE_SIZE: u64 = 50 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
    Upload,
    Download,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferStatus {
    InProgress,
    Completed,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct TransferItem {
    pub id: u64,
    pub name: String,
    pub direction: TransferDirection,
    pub total_bytes: u64,
    pub done_bytes: u64,
    pub status: TransferStatus,
    pub saved_path: Option<PathBuf>,
}

pub type TransferList = Arc<Mutex<Vec<TransferItem>>>;

struct IncomingTransfer {
    path: PathBuf,
    file: File,
    hasher: blake3::Hasher,
    expected_size: u64,
    received_bytes: u64,
    target: FileTarget,
}

/// Manages incoming chunked file transfers and writes them to `Downloads/LapiDesk`.
pub struct FileReceiver {
    active: HashMap<u64, IncomingTransfer>,
    transfers: TransferList,
}

impl FileReceiver {
    pub fn new(transfers: TransferList) -> Self {
        Self {
            active: HashMap::new(),
            transfers,
        }
    }

    pub fn on_start(&mut self, transfer_id: u64, name: String, size: u64, target: FileTarget) {
        let safe_name = sanitize_filename(&name);
        let base_dir = match target {
            FileTarget::Desktop => AppConfig::desktop_dir(),
            FileTarget::Downloads | FileTarget::Clipboard => AppConfig::downloads_dir(),
        };
        let dest = unique_dest_path(&base_dir, &safe_name);
        match File::create(&dest) {
            Ok(file) => {
                self.active.insert(
                    transfer_id,
                    IncomingTransfer {
                        path: dest.clone(),
                        file,
                        hasher: blake3::Hasher::new(),
                        expected_size: size,
                        received_bytes: 0,
                        target,
                    },
                );
                let mut list = self.transfers.lock().unwrap();
                list.insert(
                    0,
                    TransferItem {
                        id: transfer_id,
                        name: safe_name,
                        direction: TransferDirection::Download,
                        total_bytes: size,
                        done_bytes: 0,
                        status: TransferStatus::InProgress,
                        saved_path: Some(dest),
                    },
                );
                list.truncate(30);
            }
            Err(e) => {
                let mut list = self.transfers.lock().unwrap();
                list.insert(
                    0,
                    TransferItem {
                        id: transfer_id,
                        name: safe_name,
                        direction: TransferDirection::Download,
                        total_bytes: size,
                        done_bytes: 0,
                        status: TransferStatus::Failed(e.to_string()),
                        saved_path: None,
                    },
                );
            }
        }
    }

    pub fn on_chunk(&mut self, transfer_id: u64, data: &[u8]) {
        if let Some(inc) = self.active.get_mut(&transfer_id) {
            if inc.file.write_all(data).is_ok() {
                inc.hasher.update(data);
                inc.received_bytes += data.len() as u64;
                if let Ok(mut list) = self.transfers.lock() {
                    if let Some(item) = list.iter_mut().find(|i| i.id == transfer_id) {
                        item.done_bytes = inc.received_bytes;
                    }
                }
            }
        }
    }

    /// Finishes the file transfer, verifies BLAKE3 hash, and returns `(saved_path, target)`.
    pub fn on_end(
        &mut self,
        transfer_id: u64,
        expected_hash: [u8; 32],
    ) -> Result<(PathBuf, FileTarget), String> {
        let Some(mut inc) = self.active.remove(&transfer_id) else {
            return Err("Transferencia desconocida".to_string());
        };
        let _ = inc.file.flush();
        let actual_hash = *inc.hasher.finalize().as_bytes();
        let ok = actual_hash == expected_hash && inc.received_bytes == inc.expected_size;

        if let Ok(mut list) = self.transfers.lock() {
            if let Some(item) = list.iter_mut().find(|i| i.id == transfer_id) {
                item.done_bytes = inc.received_bytes;
                item.status = if ok {
                    TransferStatus::Completed
                } else {
                    TransferStatus::Failed("Verificación de integridad fallida".to_string())
                };
            }
        }

        if ok {
            if inc.target == FileTarget::Clipboard {
                let _ = clipboard::write_clipboard_files(&[inc.path.clone()]);
            }
            Ok((inc.path, inc.target))
        } else {
            let _ = std::fs::remove_file(&inc.path);
            Err("El archivo recibido está corrupto".to_string())
        }
    }

    pub fn on_cancel(&mut self, transfer_id: u64, reason: String) {
        if let Some(inc) = self.active.remove(&transfer_id) {
            let _ = std::fs::remove_file(&inc.path);
        }
        if let Ok(mut list) = self.transfers.lock() {
            if let Some(item) = list.iter_mut().find(|i| i.id == transfer_id) {
                item.status = TransferStatus::Failed(reason);
            }
        }
    }
}

/// Spawns a background task to stream a local file in 256 KB chunks into `out_tx`.
pub fn spawn_send_file(
    path: PathBuf,
    target: FileTarget,
    out_tx: mpsc::Sender<SessionMessage>,
    transfers: TransferList,
) {
    let transfer_id: u64 = rand::random();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "archivo.bin".to_string());
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);

    {
        let mut list = transfers.lock().unwrap();
        list.insert(
            0,
            TransferItem {
                id: transfer_id,
                name: name.clone(),
                direction: TransferDirection::Upload,
                total_bytes: size,
                done_bytes: 0,
                status: TransferStatus::InProgress,
                saved_path: Some(path.clone()),
            },
        );
        list.truncate(30);
    }

    tokio::task::spawn_blocking(move || {
        let Ok(mut file) = File::open(&path) else {
            mark_upload_failed(&transfers, transfer_id, "No se pudo abrir el archivo");
            return;
        };

        if out_tx
            .blocking_send(SessionMessage::FileTransferStart {
                transfer_id,
                name,
                size,
                target,
            })
            .is_err()
        {
            mark_upload_failed(&transfers, transfer_id, "Conexión cerrada");
            return;
        }

        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; FILE_CHUNK_SIZE];
        let mut offset = 0u64;

        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    hasher.update(&buf[..n]);
                    if out_tx
                        .blocking_send(SessionMessage::FileTransferChunk {
                            transfer_id,
                            offset,
                            data: buf[..n].to_vec(),
                        })
                        .is_err()
                    {
                        mark_upload_failed(&transfers, transfer_id, "Conexión cerrada");
                        return;
                    }
                    offset += n as u64;
                    if let Ok(mut list) = transfers.lock() {
                        if let Some(item) = list.iter_mut().find(|i| i.id == transfer_id) {
                            item.done_bytes = offset;
                        }
                    }
                }
                Err(e) => {
                    let _ = out_tx.blocking_send(SessionMessage::FileTransferCancel {
                        transfer_id,
                        reason: e.to_string(),
                    });
                    mark_upload_failed(&transfers, transfer_id, &e.to_string());
                    return;
                }
            }
        }

        let hash = *hasher.finalize().as_bytes();
        let _ = out_tx.blocking_send(SessionMessage::FileTransferEnd {
            transfer_id,
            blake3_hash: hash,
        });

        if let Ok(mut list) = transfers.lock() {
            if let Some(item) = list.iter_mut().find(|i| i.id == transfer_id) {
                item.done_bytes = size;
                item.status = TransferStatus::Completed;
            }
        }
    });
}

fn mark_upload_failed(transfers: &TransferList, id: u64, reason: &str) {
    if let Ok(mut list) = transfers.lock() {
        if let Some(item) = list.iter_mut().find(|i| i.id == id) {
            item.status = TransferStatus::Failed(reason.to_string());
        }
    }
}

fn sanitize_filename(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "archivo".to_string());
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect();
    if cleaned.is_empty() {
        "archivo".to_string()
    } else {
        cleaned
    }
}

fn unique_dest_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(filename)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "archivo".to_string());
    let ext = Path::new(filename)
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    for idx in 1..10_000 {
        let next = dir.join(format!("{} ({}){}", stem, idx, ext));
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{}_{}{}", stem, rand::random::<u32>(), ext))
}
