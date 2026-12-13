use serde::Deserialize;
use std::io::Read;
use std::sync::{Arc, Mutex};

pub const GITHUB_REPO: &str = "GonzaCass/LapiDesk";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub html_url: String,
    pub download_url: Option<String>,
    pub notes: String,
}

#[derive(Debug, Clone)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading(String),
    Error(String),
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

fn parse_semver(s: &str) -> (u32, u32, u32) {
    let clean = s.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean.split('.');
    let major = parts
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    let minor = parts
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|p| p.split('-').next())
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    (major, minor, patch)
}

pub fn is_newer(remote: &str, local: &str) -> bool {
    parse_semver(remote) > parse_semver(local)
}

/// Removes any leftover `.old` executable left after a self-update restart.
pub fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe() {
        let mut old = exe.clone().into_os_string();
        old.push(".old");
        let old_path = std::path::PathBuf::from(old);
        if old_path.exists() {
            let _ = std::fs::remove_file(old_path);
        }
    }
}

/// Checks GitHub Releases asynchronously in a background thread.
pub fn check_for_updates(state: Arc<Mutex<UpdateState>>, ctx: egui::Context) {
    *state.lock().unwrap() = UpdateState::Checking;
    ctx.request_repaint();

    std::thread::spawn(move || {
        let url = format!(
            "https://api.github.com/repos/{}/releases/latest",
            GITHUB_REPO
        );
        let res = ureq::get(&url)
            .set("User-Agent", &format!("LapiDesk/{}", CURRENT_VERSION))
            .set("Accept", "application/vnd.github+json")
            .timeout(std::time::Duration::from_secs(10))
            .call();

        let next_state = match res {
            Ok(resp) => match resp.into_json::<GhRelease>() {
                Ok(rel) => {
                    if is_newer(&rel.tag_name, CURRENT_VERSION) {
                        let download_url = rel
                            .assets
                            .iter()
                            .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
                            .map(|a| a.browser_download_url.clone());
                        UpdateState::Available(ReleaseInfo {
                            version: rel.tag_name,
                            html_url: rel.html_url,
                            download_url,
                            notes: rel.body,
                        })
                    } else {
                        UpdateState::UpToDate
                    }
                }
                Err(e) => UpdateState::Error(format!("Respuesta inválida: {}", e)),
            },
            Err(ureq::Error::Status(404, _)) => UpdateState::UpToDate,
            Err(e) => UpdateState::Error(format!("No se pudo verificar: {}", e)),
        };

        *state.lock().unwrap() = next_state;
        ctx.request_repaint();
    });
}

/// Downloads the updated Windows binary, swaps it atomically in place, and relaunches LapiDesk.
pub fn download_and_install(
    info: ReleaseInfo,
    state: Arc<Mutex<UpdateState>>,
    ctx: egui::Context,
) {
    let Some(download_url) = info.download_url.clone() else {
        open_url(&info.html_url);
        return;
    };

    *state.lock().unwrap() = UpdateState::Downloading(format!("Descargando {}...", info.version));
    ctx.request_repaint();

    std::thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let mut new_os = current_exe.clone().into_os_string();
            new_os.push(".new");
            let new_path = std::path::PathBuf::from(new_os);

            let mut old_os = current_exe.clone().into_os_string();
            old_os.push(".old");
            let old_path = std::path::PathBuf::from(old_os);

            let resp = ureq::get(&download_url)
                .set("User-Agent", &format!("LapiDesk/{}", CURRENT_VERSION))
                .timeout(std::time::Duration::from_secs(120))
                .call()
                .map_err(|e| format!("Error descargando actualización: {}", e))?;

            let mut bytes = Vec::with_capacity(4 * 1024 * 1024);
            resp.into_reader()
                .take(128 * 1024 * 1024)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("Error leyendo descarga: {}", e))?;

            if bytes.len() < 100_000 || &bytes[..2] != b"MZ" {
                return Err("El archivo descargado no es un ejecutable válido".to_string());
            }

            std::fs::write(&new_path, &bytes)
                .map_err(|e| format!("No se pudo guardar la actualización: {}", e))?;

            let _ = std::fs::remove_file(&old_path);
            std::fs::rename(&current_exe, &old_path)
                .map_err(|e| format!("No se pudo reemplazar el ejecutable actual: {}", e))?;

            if let Err(e) = std::fs::rename(&new_path, &current_exe) {
                let _ = std::fs::rename(&old_path, &current_exe);
                return Err(format!("No se pudo activar la nueva versión: {}", e));
            }

            let _ = std::process::Command::new(&current_exe).spawn();
            std::process::exit(0);
        })();

        if let Err(err) = result {
            *state.lock().unwrap() = UpdateState::Error(err);
            ctx.request_repaint();
        }
    });
}

pub fn open_url(url: &str) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(0x08000000)
            .spawn();
    }
}
