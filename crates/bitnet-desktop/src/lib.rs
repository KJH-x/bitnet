//! User-session desktop activation. The authentication engine has its own IPC.

mod activation;
mod lifecycle;
pub use lifecycle::{allow_recovery, lifecycle};
pub mod notifications;
#[cfg(windows)]
pub mod restart;
pub mod tray;

#[cfg(windows)]
pub use activation::StartupRequest;
pub use activation::{
    acquire, activation_retryable, probe_tray, request, show_startup_error, Incoming, Intent,
    Launch, Role,
};

use std::{
    io,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn preview_only() -> bool {
    std::env::var("BITNET_SIMULATE_ONLY").as_deref() == Ok("1")
}

pub fn preferred_scope() -> Option<bitnet_core::Scope> {
    use bitnet_core::Scope;
    let paths = bitnet_platform::paths(Scope::User).ok()?;
    let data = bitnet_platform::read_private_file(&paths.data_dir.join("desktop/scope")).ok()??;
    match data.as_slice() {
        b"user" => Some(Scope::User),
        b"system" => Some(Scope::System),
        _ => None,
    }
}

pub fn save_scope(scope: bitnet_core::Scope) -> Result<(), bitnet_core::AppError> {
    use bitnet_core::Scope;
    let paths = bitnet_platform::paths(Scope::User)?;
    let directory = paths.data_dir.join("desktop");
    bitnet_platform::prepare_private_directory(&directory)?;
    bitnet_platform::write_private_file(
        &directory.join("scope"),
        match scope {
            Scope::User => b"user",
            Scope::System => b"system",
        },
    )
}

pub fn launch_sibling(name: &str, arguments: &[&str]) -> io::Result<Child> {
    let name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let path = std::env::current_exe()?.with_file_name(name);
    let mut command = Command::new(path);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command.spawn()
}

/// A Windows shortcut starts a launcher, then the tray owns the real window.
#[cfg(windows)]
pub fn launch_through_tray(startup: StartupRequest) -> io::Result<()> {
    let preview = preview_only();
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut started = false;
    loop {
        match request(Role::Tray, Intent::Startup(startup), preview) {
            Ok(true) => break,
            Err(error) if no_endpoint(&error) && !started => {
                launch_sibling("bitnet-tray", &[])?;
                started = true;
            }
            Ok(false) => {}
            Err(error) if activation_retryable(&error) || no_endpoint(&error) => {}
            Err(error) => return Err(error),
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(40));
    }

    // A startup that was requested to stay hidden may legitimately have no
    // window. For an explicit open, report a failed spawn to the launcher.
    if !startup.hidden {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match request(Role::Gui, Intent::Probe, preview) {
                Ok(true) => break,
                Ok(false) => {}
                Err(error) if activation_retryable(&error) || no_endpoint(&error) => {}
                Err(error) => return Err(error),
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(Duration::from_millis(40));
        }
    }
    Ok(())
}

fn no_endpoint(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

/// Probe the current graphical session, starting a helper when none owns it.
/// Never treat a bound endpoint as an available tray icon.
pub fn ensure_tray() -> bool {
    let preview = preview_only();
    match probe_tray(preview) {
        Ok(ready) => return ready,
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => return false,
        Err(_) => {}
    }
    let Ok(mut child) = launch_sibling("bitnet-tray", &[]) else {
        return false;
    };
    let start = Instant::now();
    let ready = loop {
        match probe_tray(preview) {
            Ok(true) => break true,
            Ok(false) if start.elapsed() >= Duration::from_secs(2) => break false,
            Err(_) if start.elapsed() >= Duration::from_secs(2) => break false,
            _ => {}
        }
        if child.try_wait().ok().flatten().is_some() {
            break probe_tray(preview).unwrap_or(false);
        }
        thread::sleep(Duration::from_millis(40));
    };
    // On Unix the GUI can stay open after the tray exits. Reap the child then.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    ready
}
