pub mod crypto;
pub mod messages;
pub mod transport;

pub use crypto::{
    compute_auth_proof, verify_auth_proof, EncryptedReader, EncryptedStream, EncryptedWriter,
    ProtocolError, Role,
};
pub use messages::{
    FileEntryMeta, FileTarget, MonitorInfo, MouseBtn, RelayRequest, RelayResponse, SessionMessage,
    VideoTile, DEFAULT_RELAY_PORT, MAX_FRAME_SIZE, PROTOCOL_VERSION,
};
pub use transport::{connect_relay, RelayStream};

use rand::Rng;

/// Generates a 9-digit numeric ID (e.g. "482910357").
pub fn generate_host_code() -> String {
    let mut rng = rand::thread_rng();
    let num: u32 = rng.gen_range(100_000_000..=999_999_999);
    num.to_string()
}

/// Generates a 6-digit numeric session password (e.g. "739204").
pub fn generate_password() -> String {
    let mut rng = rand::thread_rng();
    let num: u32 = rng.gen_range(100_000..=999_999);
    num.to_string()
}

/// Formats a 9-digit code with spaces for readability: "482910357" -> "482 910 357".
pub fn format_code(raw: &str) -> String {
    let clean = normalize_code(raw);
    if clean.len() == 9 {
        format!("{} {} {}", &clean[0..3], &clean[3..6], &clean[6..9])
    } else {
        clean
    }
}

/// Strips spaces, dashes, and non-alphanumeric characters, uppercasing letters.
pub fn normalize_code(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Formats a byte size into a human-readable string (KB, MB, GB).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}
