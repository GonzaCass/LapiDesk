use directories::{ProjectDirs, UserDirs};
use lapidesk_protocol::generate_host_code;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Default relay address baked at compile time via `LAPIDESK_DEFAULT_RELAY`,
/// falling back to a generic self-hosted placeholder for public builds.
pub const DEFAULT_RELAY_ADDR: &str = match option_env!("LAPIDESK_DEFAULT_RELAY") {
    Some(v) => v,
    None => "relay.example.com",
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentPeer {
    pub code: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnattendedConfig {
    pub host_code: String,
    pub relay_addr: String,
    pub fixed_password: String,
}

impl UnattendedConfig {
    pub fn path() -> PathBuf {
        PathBuf::from(r"C:\ProgramData\LapiDesk\unattended.json")
    }

    pub fn load() -> Option<Self> {
        let text = std::fs::read_to_string(Self::path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self) -> Result<(), String> {
        let p = Self::path();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&p, json).map_err(|e| e.to_string())
    }

    pub fn delete() {
        let _ = std::fs::remove_file(Self::path());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub host_code: String,
    pub relay_addr: String,
    pub quality: u8,
    pub max_fps: u8,
    #[serde(default = "default_true")]
    pub auto_quality: bool,
    pub clipboard_sync: bool,
    #[serde(default = "default_true")]
    pub require_approval: bool,
    #[serde(default)]
    pub trusted_viewers: Vec<String>,
    pub recent_peers: Vec<RecentPeer>,
}

fn default_true() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            host_code: generate_host_code(),
            relay_addr: DEFAULT_RELAY_ADDR.to_string(),
            quality: 65,
            max_fps: 24,
            auto_quality: true,
            clipboard_sync: true,
            require_approval: true,
            trusted_viewers: Vec::new(),
            recent_peers: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        if let Some(dirs) = ProjectDirs::from("com", "LapiDesk", "LapiDesk") {
            dirs.config_dir().join("config.json")
        } else {
            PathBuf::from("lapidesk_config.json")
        }
    }

    pub fn thumbs_dir() -> PathBuf {
        let dir = Self::config_path()
            .parent()
            .map(|p| p.join("thumbs"))
            .unwrap_or_else(|| PathBuf::from("thumbs"));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    pub fn peer_thumb_path(code: &str) -> PathBuf {
        let clean: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        Self::thumbs_dir().join(format!("{}.jpg", clean))
    }

    pub fn downloads_dir() -> PathBuf {
        let base = UserDirs::new()
            .and_then(|u| u.download_dir().map(|p| p.to_path_buf()))
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join("LapiDesk");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    pub fn desktop_dir() -> PathBuf {
        let dir = UserDirs::new()
            .and_then(|u| u.desktop_dir().map(|p| p.to_path_buf()))
            .unwrap_or_else(Self::downloads_dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<AppConfig>(&text) {
                return cfg;
            }
        }
        let cfg = Self::default();
        cfg.save();
        cfg
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(&path, json);
        }
    }

    pub fn remember_peer(&mut self, code: &str, default_label: &str) {
        let existing_label = self
            .recent_peers
            .iter()
            .find(|p| p.code == code)
            .map(|p| p.label.clone());
        self.recent_peers.retain(|p| p.code != code);
        self.recent_peers.insert(
            0,
            RecentPeer {
                code: code.to_string(),
                label: existing_label.unwrap_or_else(|| default_label.to_string()),
            },
        );
        self.recent_peers.truncate(10);
        self.save();
    }

    /// Updates a recent peer's label automatically if it still only had the raw numeric code.
    pub fn update_peer_hostname(&mut self, code: &str, hostname: &str) {
        if let Some(peer) = self.recent_peers.iter_mut().find(|p| p.code == code) {
            let digits_only: String = peer.label.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
            if digits_only == code && !hostname.trim().is_empty() {
                peer.label = hostname.trim().to_string();
                self.save();
            }
        }
    }

    pub fn rename_peer(&mut self, code: &str, new_label: &str) {
        let trimmed = new_label.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(peer) = self.recent_peers.iter_mut().find(|p| p.code == code) {
            peer.label = trimmed.to_string();
            self.save();
        }
    }

    pub fn remove_peer(&mut self, code: &str) {
        self.recent_peers.retain(|p| p.code != code);
        self.save();
    }

    pub fn is_viewer_trusted(&self, viewer_id: &str) -> bool {
        !viewer_id.is_empty() && self.trusted_viewers.iter().any(|v| v == viewer_id)
    }

    pub fn trust_viewer(&mut self, viewer_id: &str) {
        let id = viewer_id.trim();
        if !id.is_empty() && !self.trusted_viewers.iter().any(|v| v == id) {
            self.trusted_viewers.push(id.to_string());
            self.save();
        }
    }
}
