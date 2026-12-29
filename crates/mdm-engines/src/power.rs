use mdm_models::PostQueueAction;

/// Executes an OS-level post-queue action cleanly on Windows.
/// `ExitApp` is handled by the caller/UI layer so databases flush gracefully.
pub fn execute_power_action(
    action: PostQueueAction,
    custom_command: Option<&str>,
) -> Result<(), String> {
    match action {
        PostQueueAction::None | PostQueueAction::ExitApp => Ok(()),
        PostQueueAction::PlaySound => {
            play_system_chime();
            Ok(())
        }
        PostQueueAction::Lock => lock_workstation(),
        PostQueueAction::Sleep => suspend_system(false),
        PostQueueAction::Hibernate => suspend_system(true),
        PostQueueAction::Shutdown => shutdown_system(),
        PostQueueAction::RunCommand => {
            let cmd_str = custom_command
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Custom post-queue command is empty.".to_string())?;
            run_custom_command(cmd_str)
        }
    }
}

pub fn play_system_chime() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "[System.Media.SystemSounds]::Asterisk.Play(); Start-Sleep -Milliseconds 350",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

#[cfg(windows)]
fn lock_workstation() -> Result<(), String> {
    let ok = unsafe { windows_sys::Win32::System::Shutdown::LockWorkStation() };
    if ok == 0 {
        Err(format!(
            "LockWorkStation failed: {}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

#[cfg(windows)]
fn suspend_system(hibernate: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if hibernate {
        std::process::Command::new("shutdown")
            .args(["/h"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed to trigger hibernate: {e}"))?;
    } else {
        std::process::Command::new("rundll32.exe")
            .args(["powrprof.dll,SetSuspendState", "0,1,0"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed to trigger sleep: {e}"))?;
    }
    Ok(())
}

#[cfg(windows)]
fn shutdown_system() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("shutdown")
        .args(["/s", "/t", "10", "/c", "MDM queue completed"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to trigger shutdown: {e}"))?;
    Ok(())
}

#[cfg(windows)]
fn run_custom_command(cmd_str: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let parts = crate::ytdlp::split_shell_args(cmd_str);
    let Some((exe, args)) = parts.split_first() else {
        return Err("Custom command has no executable.".into());
    };
    std::process::Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to run custom command '{exe}': {e}"))?;
    Ok(())
}

#[cfg(not(windows))]
fn lock_workstation() -> Result<(), String> {
    Err("Lock workstation is only supported on Windows.".into())
}

#[cfg(not(windows))]
fn suspend_system(_hibernate: bool) -> Result<(), String> {
    Err("Sleep/Hibernate is only supported on Windows.".into())
}

#[cfg(not(windows))]
fn shutdown_system() -> Result<(), String> {
    Err("Shutdown is only supported on Windows.".into())
}

#[cfg(not(windows))]
fn run_custom_command(_cmd_str: &str) -> Result<(), String> {
    Err("Custom post-queue command is only supported on Windows.".into())
}
