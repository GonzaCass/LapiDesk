use crate::config::UnattendedConfig;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityIdentification, SetTokenInformation,
    TokenElevation, TokenPrimary, TokenSessionId, TOKEN_ALL_ACCESS, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, OpenInputDesktop, SetThreadDesktop, DESKTOP_ACCESS_FLAGS,
};
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, OpenProcessToken, TerminateProcess,
    WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub const SERVICE_NAME: &str = "LapiDeskService";
const WIN_NO_WINDOW: u32 = 0x08000000;

fn silent_cmd(program: &str, args: &[&str]) -> std::io::Result<std::process::Output> {
    Command::new(program)
        .args(args)
        .creation_flags(WIN_NO_WINDOW)
        .output()
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Returns `true` if the current process is running with Administrator privileges.
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            size,
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// Returns `true` if running as `NT AUTHORITY\SYSTEM`.
pub fn is_running_as_system() -> bool {
    std::env::var("USERNAME")
        .map(|u| u.eq_ignore_ascii_case("SYSTEM") || u.ends_with('$'))
        .unwrap_or(false)
}

/// Returns `true` if `LapiDeskService` is installed.
pub fn is_service_installed() -> bool {
    silent_cmd("sc.exe", &["query", SERVICE_NAME])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Returns `true` if `LapiDeskService` is currently RUNNING.
pub fn is_service_running() -> bool {
    silent_cmd("sc.exe", &["query", SERVICE_NAME])
        .map(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout).contains("RUNNING")
        })
        .unwrap_or(false)
}

/// Attaches the calling thread to the active input desktop (Normal Desktop, Lock Screen,
/// or UAC Secure Desktop).
pub fn sync_thread_to_input_desktop() {
    if !is_elevated() {
        return;
    }
    unsafe {
        if let Ok(hdesk) = OpenInputDesktop(
            Default::default(),
            false,
            DESKTOP_ACCESS_FLAGS(0x01FF),
        ) {
            if !hdesk.is_invalid() {
                let _ = SetThreadDesktop(hdesk);
                let _ = CloseDesktop(hdesk);
            }
        }
    }
}

/// Returns `true` when Windows is currently showing a UAC prompt / Secure Desktop that this
/// process cannot access (i.e. `OpenInputDesktop` is denied because we are not `LocalSystem`).
pub fn is_secure_desktop_blocked() -> bool {
    if is_running_as_system() {
        return false;
    }
    unsafe {
        match OpenInputDesktop(Default::default(), false, DESKTOP_ACCESS_FLAGS(0x0001)) {
            Ok(hdesk) if !hdesk.is_invalid() => {
                let _ = CloseDesktop(hdesk);
                false
            }
            _ => true,
        }
    }
}

/// Relaunches `lapidesk.exe` with Administrator privileges via a UAC prompt.
pub fn restart_as_admin(extra_args: Option<&str>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_w = to_wide(&exe.to_string_lossy());
    let verb_w = to_wide("runas");
    let args_w = extra_args.map(to_wide);

    unsafe {
        let res = ShellExecuteW(
            HWND(std::ptr::null_mut()),
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(exe_w.as_ptr()),
            args_w
                .as_ref()
                .map(|a| PCWSTR(a.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        if (res.0 as isize) <= 32 {
            return Err("No se concedieron permisos de Administrador".to_string());
        }
    }
    Ok(())
}

/// Saves `unattended.json`, copies `lapidesk.exe` to `C:\Program Files\LapiDesk\`, and installs +
/// starts `LapiDeskService` (`LocalSystem`, auto-start on boot) for permanent unattended access.
pub fn install_windows_service(cfg: Option<UnattendedConfig>) -> Result<String, String> {
    if let Some(c) = cfg {
        c.save()?;
    }

    if !is_elevated() {
        restart_as_admin(Some("--install-service"))?;
        return Ok("Solicitando permisos para instalar el servicio permanente...".to_string());
    }

    let install_dir = PathBuf::from(r"C:\Program Files\LapiDesk");
    std::fs::create_dir_all(&install_dir)
        .map_err(|e| format!("No se pudo crear carpeta de instalación: {}", e))?;
    let dest_exe = install_dir.join("lapidesk.exe");
    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;

    let _ = silent_cmd("sc.exe", &["stop", SERVICE_NAME]);
    let _ = silent_cmd("sc.exe", &["delete", SERVICE_NAME]);
    std::thread::sleep(std::time::Duration::from_millis(700));

    if current_exe != dest_exe {
        std::fs::copy(&current_exe, &dest_exe)
            .map_err(|e| format!("Error copiando ejecutable: {}", e))?;
    }

    let bin_path = format!("\"{}\" --service", dest_exe.to_string_lossy());
    let create = silent_cmd(
        "sc.exe",
        &[
            "create",
            SERVICE_NAME,
            "binPath=",
            &bin_path,
            "start=",
            "auto",
            "DisplayName=",
            "LapiDesk Acceso Permanente",
        ],
    )
    .map_err(|e| e.to_string())?;

    if !create.status.success() {
        return Err(format!(
            "sc create falló: {}",
            String::from_utf8_lossy(&create.stdout)
        ));
    }

    // Configure automatic recovery on failure
    let _ = silent_cmd(
        "sc.exe",
        &[
            "failure",
            SERVICE_NAME,
            "reset=",
            "86400",
            "actions=",
            "restart/5000/restart/5000/restart/10000",
        ],
    );

    let _ = silent_cmd("sc.exe", &["start", SERVICE_NAME]);
    Ok("Servicio permanente instalado y activo (inicia con Windows + UAC)".to_string())
}

/// Stops and removes `LapiDeskService` and deletes `unattended.json`.
pub fn uninstall_windows_service() -> Result<String, String> {
    if !is_elevated() {
        restart_as_admin(Some("--uninstall-service"))?;
        return Ok("Solicitando permisos para desinstalar el servicio...".to_string());
    }
    let _ = silent_cmd("sc.exe", &["stop", SERVICE_NAME]);
    std::thread::sleep(std::time::Duration::from_millis(500));
    let out = silent_cmd("sc.exe", &["delete", SERVICE_NAME]).map_err(|e| e.to_string())?;
    UnattendedConfig::delete();

    if out.status.success() {
        Ok("Servicio permanente desinstalado correctamente".to_string())
    } else {
        Err(format!(
            "No se pudo desinstalar: {}",
            String::from_utf8_lossy(&out.stdout)
        ))
    }
}

/// Triggers Ctrl+Alt+Del via Windows `sas.dll` when running as SYSTEM.
pub fn send_ctrl_alt_del() {
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryA(name: *const u8) -> *mut std::ffi::c_void;
        fn GetProcAddress(
            module: *mut std::ffi::c_void,
            name: *const u8,
        ) -> *mut std::ffi::c_void;
    }

    unsafe {
        let lib = LoadLibraryA(b"sas.dll\0".as_ptr());
        if !lib.is_null() {
            let proc = GetProcAddress(lib, b"SendSAS\0".as_ptr());
            if !proc.is_null() {
                let send_sas: extern "system" fn(i32) = std::mem::transmute(proc);
                send_sas(0);
            }
        }
    }
}

/// Spawns `lapidesk.exe --host-daemon` inside the active console session with the `LocalSystem`
/// token so it can capture the desktop, UAC Secure Desktop, and Lock Screen.
unsafe fn spawn_daemon_in_session(session_id: u32) -> Option<HANDLE> {
    let mut current_token = HANDLE::default();
    if OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut current_token).is_err() {
        return None;
    }

    let mut dup_token = HANDLE::default();
    let dup_ok = DuplicateTokenEx(
        current_token,
        TOKEN_ALL_ACCESS,
        None,
        SecurityIdentification,
        TokenPrimary,
        &mut dup_token,
    )
    .is_ok();
    let _ = CloseHandle(current_token);
    if !dup_ok {
        return None;
    }

    let sid = session_id;
    let set_ok = SetTokenInformation(
        dup_token,
        TokenSessionId,
        (&sid as *const u32) as *const _,
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok();
    if !set_ok {
        let _ = CloseHandle(dup_token);
        return None;
    }

    let exe = std::env::current_exe().ok()?;
    let cmd_str = format!("\"{}\" --host-daemon", exe.to_string_lossy());
    let mut cmd_w = to_wide(&cmd_str);
    let mut desktop_w = to_wide(r"winsta0\default");

    let mut si = STARTUPINFOW::default();
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    si.lpDesktop = PWSTR(desktop_w.as_mut_ptr());

    let mut pi = PROCESS_INFORMATION::default();
    let created = CreateProcessAsUserW(
        dup_token,
        PCWSTR::null(),
        PWSTR(cmd_w.as_mut_ptr()),
        None,
        None,
        false,
        CREATE_NO_WINDOW,
        None,
        PCWSTR::null(),
        &si,
        &mut pi,
    )
    .is_ok();

    let _ = CloseHandle(dup_token);
    if created {
        let _ = CloseHandle(pi.hThread);
        Some(pi.hProcess)
    } else {
        None
    }
}

/// Runs LapiDesk as a `LocalSystem` Windows Service (`--service`).
/// Launches and supervises `lapidesk.exe --host-daemon` in the active console session.
pub fn run_as_windows_service() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::System::Services::{
        RegisterServiceCtrlHandlerW, SetServiceStatus, StartServiceCtrlDispatcherW,
        SERVICE_ACCEPT_STOP, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING,
        SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
        SERVICE_WIN32_OWN_PROCESS,
    };

    static STOP_FLAG: AtomicBool = AtomicBool::new(false);
    static mut STATUS_HANDLE: SERVICE_STATUS_HANDLE = SERVICE_STATUS_HANDLE(std::ptr::null_mut());

    unsafe extern "system" fn ctrl_handler(ctrl: u32) {
        if ctrl == SERVICE_CONTROL_STOP {
            STOP_FLAG.store(true, Ordering::SeqCst);
            let status = SERVICE_STATUS {
                dwServiceType: SERVICE_WIN32_OWN_PROCESS,
                dwCurrentState: SERVICE_STOPPED,
                dwControlsAccepted: 0,
                dwWin32ExitCode: 0,
                dwServiceSpecificExitCode: 0,
                dwCheckPoint: 0,
                dwWaitHint: 0,
            };
            let _ = SetServiceStatus(STATUS_HANDLE, &status);
        }
    }

    unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
        let name_w = to_wide(SERVICE_NAME);
        if let Ok(h) = RegisterServiceCtrlHandlerW(PCWSTR(name_w.as_ptr()), Some(ctrl_handler)) {
            STATUS_HANDLE = h;
            let pending = SERVICE_STATUS {
                dwServiceType: SERVICE_WIN32_OWN_PROCESS,
                dwCurrentState: SERVICE_START_PENDING,
                dwControlsAccepted: 0,
                dwWin32ExitCode: 0,
                dwServiceSpecificExitCode: 0,
                dwCheckPoint: 0,
                dwWaitHint: 3000,
            };
            let _ = SetServiceStatus(h, &pending);

            let running = SERVICE_STATUS {
                dwServiceType: SERVICE_WIN32_OWN_PROCESS,
                dwCurrentState: SERVICE_RUNNING,
                dwControlsAccepted: SERVICE_ACCEPT_STOP,
                dwWin32ExitCode: 0,
                dwServiceSpecificExitCode: 0,
                dwCheckPoint: 0,
                dwWaitHint: 0,
            };
            let _ = SetServiceStatus(h, &running);

            let mut child_proc: Option<HANDLE> = None;
            let mut active_sid: u32 = 0xFFFFFFFF;

            while !STOP_FLAG.load(Ordering::SeqCst) {
                let current_sid = WTSGetActiveConsoleSessionId();
                let need_spawn = match child_proc {
                    None => current_sid != 0xFFFFFFFF,
                    Some(hproc) => {
                        let exited = WaitForSingleObject(hproc, 0).0 == 0;
                        if exited || current_sid != active_sid {
                            let _ = TerminateProcess(hproc, 0);
                            let _ = CloseHandle(hproc);
                            child_proc = None;
                            current_sid != 0xFFFFFFFF
                        } else {
                            false
                        }
                    }
                };

                if need_spawn {
                    if let Some(hproc) = spawn_daemon_in_session(current_sid) {
                        child_proc = Some(hproc);
                        active_sid = current_sid;
                    }
                }

                std::thread::sleep(std::time::Duration::from_secs(2));
            }

            if let Some(hproc) = child_proc {
                let _ = TerminateProcess(hproc, 0);
                let _ = CloseHandle(hproc);
            }
        }
    }

    let mut name_w = to_wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name_w.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR::null(),
            lpServiceProc: None,
        },
    ];

    unsafe {
        let _ = StartServiceCtrlDispatcherW(table.as_ptr());
    }
}
