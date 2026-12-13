use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 1;
pub const DEFAULT_RELAY_PORT: u16 = 7878;
/// 32 MB max encrypted frame payload (supports high-res PNG clipboard images & keyframes).
pub const MAX_FRAME_SIZE: usize = 32 * 1024 * 1024;
/// 64 KB max unencrypted relay control message.
pub const MAX_RELAY_MSG_SIZE: usize = 64 * 1024;

/// Messages sent from a client (Host or Viewer) to the Relay Server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RelayRequest {
    /// Host registers its control connection under `code`.
    RegisterHost {
        version: u16,
        code: String,
    },
    /// Viewer asks the relay to pair it with the Host owning `code`.
    ConnectHost {
        version: u16,
        code: String,
    },
    /// Host opens a fresh data connection to accept a pending viewer session.
    AcceptSession {
        token: String,
    },
    /// Keepalive ping on the Host control connection.
    Ping,
    /// Query which host codes from the list are currently online on the relay.
    QueryOnline {
        codes: Vec<String>,
    },
}

/// Messages sent from the Relay Server to a client.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RelayResponse {
    /// Confirmation that the Host is registered and reachable under `code`.
    HostRegistered {
        code: String,
    },
    /// Notification on the Host control connection that a Viewer is waiting.
    IncomingSession {
        token: String,
    },
    /// Sent to both Host data connection and Viewer right before raw byte bridging starts.
    SessionReady,
    /// Keepalive pong.
    Pong,
    /// Human-readable error message.
    Error(String),
    // --- Appended variants (always add new variants at the end for bincode compatibility) ---
    /// Subset of queried codes that are currently online.
    OnlineStatus {
        online_codes: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseBtn {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoTile {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub jpeg_data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileTarget {
    Downloads,
    Desktop,
    Clipboard,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntryMeta {
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

/// Encrypted messages exchanged directly between Host and Viewer inside the bridged tunnel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SessionMessage {
    // --- Authentication (runs immediately after X25519 key exchange) ---
    AuthChallenge {
        nonce: [u8; 32],
        host_name: String,
        screen_width: u32,
        screen_height: u32,
    },
    AuthResponse {
        proof: [u8; 32],
        viewer_id: String,
        viewer_name: String,
    },
    AuthResult {
        accepted: bool,
        reason: Option<String>,
    },

    // --- Video streaming ---
    VideoFrame {
        width: u32,
        height: u32,
        full_frame: bool,
        tiles: Vec<VideoTile>,
    },
    RequestKeyFrame,
    SetQuality {
        quality: u8,
        max_fps: u8,
    },

    // --- Multi-monitor ---
    MonitorList {
        monitors: Vec<MonitorInfo>,
        /// `None` = all monitors combined (virtual desktop), `Some(i)` = monitor index `i`.
        active_index: Option<usize>,
    },
    SelectMonitor {
        index: Option<usize>,
    },

    // --- Audio (System loopback + Bidirectional Microphone, IMA-ADPCM compressed) ---
    AudioFrame {
        /// `true` = remote system audio, `false` = voice microphone.
        is_system: bool,
        sample_rate: u32,
        predictor: i16,
        step_index: u8,
        sample_count: u32,
        adpcm_data: Vec<u8>,
    },
    SetAudioOptions {
        system_audio: bool,
        mic_enabled: bool,
    },

    // --- Privileges / UAC ---
    HostPrivileges {
        is_elevated: bool,
        is_service: bool,
    },
    SendCtrlAltDel,

    // --- Remote Input ---
    MouseMove {
        /// Normalized 0.0..=1.0
        x: f32,
        /// Normalized 0.0..=1.0
        y: f32,
    },
    MouseButton {
        button: MouseBtn,
        pressed: bool,
    },
    MouseWheel {
        delta_x: i32,
        delta_y: i32,
    },
    KeyEvent {
        /// Windows Virtual Key code (VK_*)
        vk: u16,
        pressed: bool,
    },
    /// Atomic key combination (e.g. Win+R, Win+Tab, Alt+Tab, Shift+Tab, Ctrl+Shift+Esc).
    KeyCombo {
        vks: Vec<u16>,
    },
    TextInput {
        text: String,
    },

    // --- Bidirectional Clipboard ---
    ClipboardText {
        text: String,
    },
    ClipboardImage {
        width: u32,
        height: u32,
        png_data: Vec<u8>,
    },

    // --- Bidirectional File Transfer (also used for file copy-paste via CF_HDROP) ---
    FileTransferStart {
        transfer_id: u64,
        name: String,
        size: u64,
        target: FileTarget,
    },
    FileTransferChunk {
        transfer_id: u64,
        offset: u64,
        data: Vec<u8>,
    },
    FileTransferEnd {
        transfer_id: u64,
        blake3_hash: [u8; 32],
    },
    FileTransferCancel {
        transfer_id: u64,
        reason: String,
    },

    // --- Session Chat ---
    ChatMessage {
        sender: String,
        text: String,
    },

    // --- Keepalive & Control ---
    Ping {
        timestamp_ms: u64,
    },
    Pong {
        timestamp_ms: u64,
    },
    Disconnect,

    // --- Appended variants (ALWAYS add new variants at the end for bincode compatibility) ---
    /// Sent by Host while waiting for the remote user to approve a first-time connection.
    AuthPending {
        host_name: String,
    },
    /// Notifies the viewer when the host enters or leaves Windows UAC / Secure Desktop.
    SecureDesktop {
        active: bool,
    },
}
