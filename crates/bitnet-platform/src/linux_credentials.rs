//! Systemd credential delivery for Linux system services.
use bitnet_core::{AppError, ErrorCode};
use std::{
    ffi::{CStr, CString, OsStr},
    fs::{File, Metadata},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path},
};
use zeroize::Zeroizing;

const MASTERKEY: &CStr = c"masterkey";
const RUNTIME_CREDENTIALS: &CStr = c"credentials";
const RUNTIME_DIR: &str = "/run/bitnet";
const NATIVE_DIRECTORY: &str = "CREDENTIALS_DIRECTORY";
const DIRECTORY_FLAGS: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY;
const TRAVERSE_FLAGS: libc::c_int = libc::O_PATH | libc::O_DIRECTORY;

fn credential_error(reason: &str) -> AppError {
    crate::error(ErrorCode::CredentialsUnavailable, reason)
}

pub(crate) fn system_key() -> Result<[u8; 32], AppError> {
    read_system_key(
        std::env::var_os(NATIVE_DIRECTORY).as_deref(),
        Path::new(RUNTIME_DIR),
        unsafe { libc::geteuid() },
    )
    .map(|key| *key)
}

fn read_system_key(
    native_directory: Option<&OsStr>,
    legacy_base: &Path,
    uid: u32,
) -> Result<Zeroizing<[u8; 32]>, AppError> {
    if let Some(directory) = native_directory {
        // systemd selected its native delivery path. A missing or broken
        // credential in that path must fail startup even if a legacy copy exists.
        let directory = open_directory(Path::new(directory))
            .map_err(|_| credential_error("Cannot open the systemd credential directory"))?;
        return read_key(&directory, |metadata| {
            [0, uid].contains(&metadata.uid()) && mode(metadata) & 0o077 == 0
        })
        .map_err(|_| credential_error("The systemd masterkey is missing or invalid"));
    }
    let runtime = open_directory(legacy_base)
        .map_err(|_| credential_error("Cannot open the BitNet runtime directory"))?;
    let directory = open_at(&runtime, RUNTIME_CREDENTIALS, DIRECTORY_FLAGS, 0)
        .map_err(|_| credential_error("Cannot open the staged credential directory"))?;
    let metadata = directory
        .metadata()
        .map_err(|_| credential_error("Cannot inspect the staged credential directory"))?;
    if uid == 0 || metadata.uid() != uid || mode(&metadata) != 0o700 {
        return Err(credential_error(
            "The staged credential directory is unsafe",
        ));
    }
    read_key(&directory, |metadata| {
        metadata.uid() == uid && mode(metadata) == 0o400
    })
    .map_err(|_| credential_error("The staged masterkey is missing or invalid"))
}

/// Stage only the fixed systemd credential, under the service's runtime directory.
pub fn stage() -> Result<(), &'static str> {
    if unsafe { libc::geteuid() } != 0 {
        return Err("root_required");
    }
    let native = std::env::var_os(NATIVE_DIRECTORY).is_some();
    let key = match read_default_source() {
        Ok(_) if native => return Ok(()),
        // A native override such as LoadCredentialEncrypted= may omit the
        // default plaintext source. The engine still checks the delivered key.
        Err(error) if native && error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Ok(key) => key,
        Err(_) => return Err("source_unsafe"),
    };

    let run = open_directory(Path::new("/run")).map_err(|_| "runtime_dir_missing")?;
    let metadata = run.metadata().map_err(|_| "runtime_dir_missing")?;
    if metadata.uid() != 0 || mode(&metadata) & 0o022 != 0 {
        return Err("runtime_dir_unsafe");
    }
    let runtime =
        open_at(&run, c"bitnet", DIRECTORY_FLAGS, 0).map_err(|_| "runtime_dir_missing")?;
    let metadata = runtime.metadata().map_err(|_| "owner_unknown")?;
    let (uid, gid) = (metadata.uid(), metadata.gid());
    if uid == 0 || gid == 0 || mode(&metadata) != 0o755 {
        return Err("owner_unknown");
    }
    stage_in(&runtime, uid, gid, &key)
}

fn read_default_source() -> io::Result<Zeroizing<[u8; 32]>> {
    let config = open_directory(Path::new("/etc/bitnet"))?;
    let metadata = config.metadata()?;
    if metadata.uid() != 0 || metadata.gid() != 0 || mode(&metadata) != 0o700 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unsafe credential source directory",
        ));
    }
    read_key(&config, |metadata| {
        metadata.uid() == 0 && metadata.gid() == 0 && mode(metadata) == 0o600
    })
}

fn stage_in(runtime: &File, uid: u32, gid: u32, key: &[u8; 32]) -> Result<(), &'static str> {
    let created = match syscall(unsafe {
        libc::mkdirat(runtime.as_raw_fd(), RUNTIME_CREDENTIALS.as_ptr(), 0o700)
    }) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
        Err(_) => return Err("staging_dir_create"),
    };
    let directory = open_at(runtime, RUNTIME_CREDENTIALS, DIRECTORY_FLAGS, 0)
        .map_err(|_| "staging_dir_unsafe")?;
    let metadata = directory.metadata().map_err(|_| "staging_dir_unsafe")?;
    let owner = if created { 0 } else { uid };
    if metadata.uid() != owner || mode(&metadata) != 0o700 {
        return Err("staging_dir_unsafe");
    }
    let key_permissions = |metadata: &Metadata| {
        metadata.uid() == uid && metadata.gid() == gid && mode(metadata) == 0o400
    };
    match read_key(&directory, key_permissions) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err("staged_key_unsafe"),
    }
    publish_staged_key(&directory, uid, gid, key, created)
}

fn publish_staged_key(
    directory: &File,
    uid: u32,
    gid: u32,
    key: &[u8; 32],
    created: bool,
) -> Result<(), &'static str> {
    let mut nonce = [0; 8];
    getrandom::getrandom(&mut nonce).map_err(|_| "staging_nonce_unavailable")?;
    let name = CString::new(format!(".masterkey.{:016x}", u64::from_ne_bytes(nonce)))
        .map_err(|_| "staged_key_create")?;
    let mut temporary = open_at(
        directory,
        &name,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )
    .map_err(|_| "staged_key_create")?;

    let result = (|| {
        temporary.write_all(key)?;
        syscall(unsafe { libc::fchmod(temporary.as_raw_fd(), 0o400) })?;
        syscall(unsafe { libc::fchown(temporary.as_raw_fd(), uid, gid) })?;
        temporary.sync_all()?;
        syscall(unsafe {
            libc::renameat(
                directory.as_raw_fd(),
                name.as_ptr(),
                directory.as_raw_fd(),
                MASTERKEY.as_ptr(),
            )
        })?;
        if created {
            syscall(unsafe { libc::fchown(directory.as_raw_fd(), uid, gid) })?;
        }
        directory.sync_all()
    })();
    if result.is_err() {
        // The temporary descriptor was exclusively created by this process.
        let _ = unsafe { libc::unlinkat(directory.as_raw_fd(), name.as_ptr(), 0) };
        return Err("staged_key_publish");
    }
    Ok(())
}

fn open_directory(path: &Path) -> io::Result<File> {
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected an absolute directory",
        ));
    }
    let mut directory = File::open("/")?;
    for component in components {
        let Component::Normal(name) = component else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid directory component",
            ));
        };
        let name = CString::new(name.as_bytes())?;
        directory = open_at(&directory, &name, TRAVERSE_FLAGS, 0)?;
    }
    Ok(directory)
}

fn open_at(
    directory: &File,
    name: &CStr,
    flags: libc::c_int,
    mode: libc::mode_t,
) -> io::Result<File> {
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            mode,
        )
    };
    if fd == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn read_key(
    directory: &File,
    allowed: impl FnOnce(&Metadata) -> bool,
) -> io::Result<Zeroizing<[u8; 32]>> {
    let mut file = open_at(directory, MASTERKEY, libc::O_RDONLY, 0)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != 32 || metadata.nlink() != 1 || !allowed(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid credential metadata",
        ));
    }
    let mut key = Zeroizing::new([0; 32]);
    let mut excess = Zeroizing::new([0]);
    file.read_exact(key.as_mut())?;
    if file.read(excess.as_mut())? != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid credential length",
        ));
    }
    Ok(key)
}

fn mode(metadata: &Metadata) -> u32 {
    metadata.mode() & 0o7777
}

fn syscall(result: libc::c_int) -> io::Result<()> {
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    fn make_key(directory: &Path, bytes: &[u8], mode: u32) {
        let path = directory.join("masterkey");
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn native_credential_is_used_and_invalid_native_paths_never_fall_back() {
        let native = tempfile::tempdir().unwrap();
        let legacy = tempfile::tempdir().unwrap();
        let uid = unsafe { libc::geteuid() };
        let legacy_uid = if uid == 0 {
            let dir = open_directory(legacy.path()).unwrap();
            stage_in(&dir, 61_234, 61_234, &[3; 32]).unwrap();
            61_234
        } else {
            let directory = legacy.path().join("credentials");
            fs::create_dir(&directory).unwrap();
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
            make_key(&directory, &[3; 32], 0o400);
            uid
        };
        let native_path = native.path().as_os_str();
        assert_eq!(
            *read_system_key(None, legacy.path(), legacy_uid).unwrap(),
            [3; 32]
        );
        for invalid in [native_path, OsStr::new(""), OsStr::new("relative")] {
            assert!(read_system_key(Some(invalid), legacy.path(), legacy_uid).is_err());
        }

        make_key(native.path(), &[5; 32], 0o400);
        assert_eq!(
            *read_system_key(Some(native_path), legacy.path(), legacy_uid).unwrap(),
            [5; 32]
        );
        fs::remove_file(native.path().join("masterkey")).unwrap();
        make_key(native.path(), &[5; 31], 0o400);
        assert!(read_system_key(Some(native_path), legacy.path(), legacy_uid).is_err());
        fs::remove_file(native.path().join("masterkey")).unwrap();
        make_key(native.path(), &[5; 32], 0o404);
        assert!(read_system_key(Some(native_path), legacy.path(), legacy_uid).is_err());
    }

    #[test]
    fn credential_open_rejects_symlinks_and_hardlinks() {
        let directory = tempfile::tempdir().unwrap();
        let real = directory.path().join("other");
        fs::write(&real, [0; 32]).unwrap();
        let key = directory.path().join("masterkey");
        std::os::unix::fs::symlink(&real, &key).unwrap();
        let directory_fd = open_directory(directory.path()).unwrap();
        assert!(read_key(&directory_fd, |_| true).is_err());
        fs::remove_file(&key).unwrap();
        fs::hard_link(&real, &key).unwrap();
        assert!(read_key(&directory_fd, |_| true).is_err());

        let child = directory.path().join("alias");
        std::os::unix::fs::symlink(directory.path(), &child).unwrap();
        assert!(open_directory(&child).is_err());
    }

    #[test]
    fn existing_untrusted_staging_directory_is_never_taken_over() {
        let runtime = tempfile::tempdir().unwrap();
        let credentials = tempfile::tempdir().unwrap();
        let outside = credentials.path().join("masterkey");
        make_key(credentials.path(), &[9; 32], 0o600);
        std::os::unix::fs::symlink(credentials.path(), runtime.path().join("credentials")).unwrap();
        let runtime_fd = open_directory(runtime.path()).unwrap();
        assert_eq!(
            stage_in(&runtime_fd, 61_234, 61_234, &[0; 32]),
            Err("staging_dir_unsafe")
        );
        assert_eq!(std::fs::read(outside).unwrap(), [9; 32]);
    }

    #[test]
    fn staging_replaces_the_key_atomically_and_removes_the_temporary_name() {
        let runtime = tempfile::tempdir().unwrap();
        let credentials = runtime.path().join("credentials");
        fs::create_dir(&credentials).unwrap();
        fs::set_permissions(&credentials, fs::Permissions::from_mode(0o700)).unwrap();
        let runtime = open_directory(runtime.path()).unwrap();
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        stage_in(&runtime, uid, gid, &[3; 32]).unwrap();

        let key = credentials.join("masterkey");
        let mut previous = File::open(&key).unwrap();
        stage_in(&runtime, uid, gid, &[5; 32]).unwrap();
        let mut unchanged = [0; 32];
        previous.read_exact(&mut unchanged).unwrap();
        assert_eq!(unchanged, [3; 32]);
        assert_eq!(fs::read(&key).unwrap(), [5; 32]);
        let metadata = fs::metadata(&key).unwrap();
        assert_eq!(
            (
                metadata.uid(),
                metadata.gid(),
                mode(&metadata),
                metadata.nlink()
            ),
            (uid, gid, 0o400, 1)
        );
        assert_eq!(fs::read_dir(credentials).unwrap().count(), 1);
    }

    #[test]
    fn failed_key_publication_removes_the_owned_temporary_file() {
        let credentials = tempfile::tempdir().unwrap();
        let destination = credentials.path().join("masterkey");
        fs::create_dir(&destination).unwrap();
        let dir = open_directory(credentials.path()).unwrap();
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        assert_eq!(
            publish_staged_key(&dir, uid, gid, &[3; 32], false),
            Err("staged_key_publish")
        );
        assert!(destination.is_dir());
        assert_eq!(fs::read_dir(credentials.path()).unwrap().count(), 1);
    }
}
