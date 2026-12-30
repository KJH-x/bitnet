use super::{answer, decode_reply, read_line, runtime, Incoming, Intent, Launch, Role, DEADLINE};
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io,
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixListener as StdListener,
    },
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::{UnixListener, UnixStream},
    sync::{mpsc, oneshot},
    time::timeout,
};

struct Paths {
    lock: PathBuf,
    socket: PathBuf,
}

impl Paths {
    fn new(role: Role, preview: bool) -> io::Result<Self> {
        let uid = unsafe { libc::geteuid() };
        let mut key = Sha256::new();
        for variable in [
            "BITNET_DATA_DIR",
            "XDG_SESSION_ID",
            "WAYLAND_DISPLAY",
            "DISPLAY",
        ] {
            key.update([0]);
            if let Some(value) = std::env::var_os(variable) {
                key.update(value.as_encoded_bytes());
            }
        }
        key.update([u8::from(preview)]);
        let key = format!("{:x}", key.finalize());
        let stem = format!("{}-{}", role.name(), &key[..16]);
        // A short fixed basename also leaves room for macOS's shorter Unix
        // socket pathname limit when $TMPDIR is long.
        let directory = PathBuf::from(format!("/tmp/bitnet-desktop-{uid}"));
        match DirBuilder::new().mode(0o700).create(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let metadata = fs::symlink_metadata(&directory)?;
        if !metadata.is_dir() || metadata.uid() != uid || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            lock: directory.join(format!("{stem}.lock")),
            socket: directory.join(format!("{stem}.sock")),
        })
    }
}

pub struct Primary {
    stop: Option<oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
    socket: PathBuf,
    _lock: File,
}

impl Drop for Primary {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // The lock's path is permanent. Removing it would allow two owners to
        // take locks on different inodes during a handoff.
        let _ = fs::remove_file(&self.socket);
    }
}

pub(super) fn acquire(role: Role, intent: Intent, preview: bool) -> io::Result<Launch> {
    let paths = Paths::new(role, preview)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&paths.lock)?;
    let metadata = lock.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    match FileExt::try_lock_exclusive(&lock) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
            let accepted = runtime()?.block_on(async {
                timeout(DEADLINE, async {
                    loop {
                        match send(&paths.socket, intent, &mut None, false).await {
                            Err(error)
                                if matches!(
                                    error.kind(),
                                    io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                                ) =>
                            {
                                tokio::time::sleep(Duration::from_millis(25)).await;
                            }
                            result => return result,
                        }
                    }
                })
                .await?
            })?;
            return if accepted.accepted() {
                Ok(Launch::Existing)
            } else {
                Err(io::ErrorKind::WouldBlock.into())
            };
        }
        Err(error) => return Err(error),
    }

    match fs::symlink_metadata(&paths.socket) {
        Ok(metadata)
            if metadata.file_type().is_socket() && metadata.uid() == unsafe { libc::geteuid() } =>
        {
            fs::remove_file(&paths.socket)?;
        }
        Ok(_) => return Err(io::ErrorKind::PermissionDenied.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = StdListener::bind(&paths.socket)?;
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let (stop, quit) = oneshot::channel();
    let (sender, inbox) = mpsc::channel(super::MAX_PENDING);
    let worker = thread::Builder::new()
        .name("bitnet-activation".into())
        .spawn(move || {
            if let Ok(runtime) = runtime() {
                runtime.block_on(async {
                    let Ok(listener) = UnixListener::from_std(listener) else {
                        return;
                    };
                    let _ = serve(listener, sender, quit).await;
                });
            }
        })?;
    Ok(Launch::Primary(
        Primary {
            stop: Some(stop),
            worker: Some(worker),
            socket: paths.socket,
            _lock: lock,
        },
        inbox,
    ))
}

pub(super) fn exchange(
    role: Role,
    intent: Intent,
    preview: bool,
    budget: Duration,
    server: &mut Option<u32>,
    detailed: bool,
) -> io::Result<super::Reply> {
    let paths = Paths::new(role, preview)?;
    runtime()?
        .block_on(async { timeout(budget, send(&paths.socket, intent, server, detailed)).await? })
}

async fn send(
    path: &Path,
    intent: Intent,
    server: &mut Option<u32>,
    detailed: bool,
) -> io::Result<super::Reply> {
    let mut stream = UnixStream::connect(path).await?;
    let peer = stream.peer_cred()?;
    if peer.uid() != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    *server = peer.pid().and_then(|pid| u32::try_from(pid).ok());
    stream
        .write_all(super::request_line(intent, detailed).as_ref())
        .await?;
    decode_reply(&read_line(&mut stream).await?, intent, *server)
}

async fn serve(
    listener: UnixListener,
    sender: mpsc::Sender<Incoming>,
    mut quit: oneshot::Receiver<()>,
) -> io::Result<()> {
    let mut jobs = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = &mut quit => break,
            _ = jobs.join_next(), if !jobs.is_empty() => {}
            incoming = listener.accept(), if jobs.len() < super::MAX_PENDING => {
                let (mut stream, _) = incoming?;
                if stream.peer_cred().map(|peer| peer.uid()).ok() != Some(unsafe { libc::geteuid() }) {
                    continue;
                }
                let sender = sender.clone();
                jobs.spawn(async move { let _ = timeout(DEADLINE, answer(&mut stream, &sender)).await; });
            }
        }
    }
    drop(listener);
    // Already accepted requests own bounded tasks. Let them deliver their
    // acknowledgements before the activation runtime is torn down.
    while jobs.join_next().await.is_some() {}
    Ok(())
}
