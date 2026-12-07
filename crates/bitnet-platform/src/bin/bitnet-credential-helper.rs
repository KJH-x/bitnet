#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    if std::env::args_os().len() != 1 {
        eprintln!("bitnet-credential-helper: invalid_arguments");
        return std::process::ExitCode::FAILURE;
    }
    match bitnet_platform::linux_credentials::stage() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("bitnet-credential-helper: {reason}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}
