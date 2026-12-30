use std::{borrow::Cow, io, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc,
};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(unix)]
use unix as native;
#[cfg(windows)]
use windows as native;

const DEADLINE: Duration = Duration::from_millis(1500);
const MAX_LINE: usize = 64;
const MAX_PENDING: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Gui,
    Tray,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Gui => "BitNetGui",
            Self::Tray => "BitNetTray",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Probe,
    Show,
    Toggle,
    Hide,
    Quit,
    EnableAutomatic,
    #[cfg(windows)]
    Startup(StartupRequest),
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartupRequest {
    pub system: bool,
    pub hidden: bool,
    pub enable_automatic: bool,
}

impl Intent {
    fn as_line(self) -> Cow<'static, [u8]> {
        let line: &'static [u8] = match self {
            Self::Probe => b"PING\n",
            Self::Show => b"SHOW\n",
            Self::Toggle => b"TOGGLE\n",
            Self::Hide => b"HIDE\n",
            Self::Quit => b"QUIT\n",
            Self::EnableAutomatic => b"AUTOMATIC\n",
            #[cfg(windows)]
            Self::Startup(startup) => {
                let mut line = b"START 000\n".to_vec();
                line[6] += u8::from(startup.system);
                line[7] += u8::from(startup.hidden);
                line[8] += u8::from(startup.enable_automatic);
                return Cow::Owned(line);
            }
        };
        Cow::Borrowed(line)
    }

    fn decode(bytes: &[u8]) -> io::Result<Self> {
        #[cfg(windows)]
        if let [system @ (b'0' | b'1'), hidden @ (b'0' | b'1'), automatic @ (b'0' | b'1'), b'\n'] =
            bytes.strip_prefix(b"START ").unwrap_or_default()
        {
            return Ok(Self::Startup(StartupRequest {
                system: *system == b'1',
                hidden: *hidden == b'1',
                enable_automatic: *automatic == b'1',
            }));
        }
        [
            Self::Probe,
            Self::Show,
            Self::Toggle,
            Self::Hide,
            Self::Quit,
            Self::EnableAutomatic,
        ]
        .into_iter()
        .find(|intent| intent.as_line().as_ref() == bytes)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
    }

    #[cfg(windows)]
    fn foreground(self) -> bool {
        matches!(
            self,
            Self::Show | Self::Toggle | Self::EnableAutomatic | Self::Startup(_)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    Accepted,
    Busy,
    Waiting,
    Cancelled,
    Protected,
}

impl Reply {
    pub(crate) fn accepted(self) -> bool {
        matches!(self, Self::Accepted | Self::Protected)
    }
}

#[derive(Clone, Debug)]
pub struct Incoming {
    pub intent: Intent,
    acknowledgement: mpsc::Sender<Reply>,
}

impl Incoming {
    pub fn reply(self, accepted: bool) {
        self.send(if accepted {
            Reply::Accepted
        } else {
            Reply::Busy
        });
    }

    /// Request accepted, but a save or export still owns the window.
    pub fn waiting(self) {
        self.send(Reply::Waiting);
    }

    pub fn cancelled(self) {
        self.send(Reply::Cancelled);
    }

    /// Ready with pending edits. Do not force recovery.
    pub fn protected(self) {
        self.send(Reply::Protected);
    }

    fn send(self, reply: Reply) {
        let _ = self.acknowledgement.try_send(reply);
    }
}

pub enum Launch {
    Primary(native::Primary, mpsc::Receiver<Incoming>),
    Existing,
}

pub fn acquire(role: Role, notify: Intent, preview: bool) -> io::Result<Launch> {
    native::acquire(role, notify, preview)
}

pub fn request(role: Role, intent: Intent, preview: bool) -> io::Result<bool> {
    native::exchange(role, intent, preview, DEADLINE, &mut None, false).map(Reply::accepted)
}

pub fn probe_tray(preview: bool) -> io::Result<bool> {
    exchange(
        Role::Tray,
        Intent::Probe,
        preview,
        Duration::from_millis(300),
        &mut None,
    )
    .map(Reply::accepted)
}

/// The kernel-provided peer id is retained even if the response times out.
pub(crate) fn exchange(
    role: Role,
    intent: Intent,
    preview: bool,
    budget: Duration,
    peer: &mut Option<u32>,
) -> io::Result<Reply> {
    *peer = None;
    native::exchange(role, intent, preview, budget, peer, role == Role::Gui)
}

pub fn activation_retryable(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::WouldBlock
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::Interrupted
            | io::ErrorKind::TimedOut
            | io::ErrorKind::UnexpectedEof
    ) {
        return true;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{
            ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED,
        };
        matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(ERROR_NO_DATA | ERROR_PIPE_BUSY | ERROR_PIPE_NOT_CONNECTED)
        )
    }
    #[cfg(not(windows))]
    false
}

pub fn show_startup_error(error: &io::Error) {
    #[cfg(windows)]
    native::show_startup_error(error);
    #[cfg(unix)]
    eprintln!("Could not open BitNet: {error}");
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

async fn read_line(reader: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(MAX_LINE);
    for _ in 0..MAX_LINE {
        let byte = reader.read_u8().await?;
        bytes.push(byte);
        if byte == b'\n' {
            return Ok(bytes);
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

// Preserve PING/PONG for Setup and launchers while allowing a coordinator
// to observe unsaved work separately from window readiness.
fn request_line(intent: Intent, detailed: bool) -> Cow<'static, [u8]> {
    if detailed && intent == Intent::Probe {
        Cow::Borrowed(b"STATE\n")
    } else {
        intent.as_line()
    }
}

fn reply_line(intent: Intent, pid: u32) -> Vec<u8> {
    if intent == Intent::Probe {
        b"PONG\n".to_vec()
    } else {
        format!("ACK {pid}\n").into_bytes()
    }
}

async fn answer(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    inbox: &mpsc::Sender<Incoming>,
) -> io::Result<()> {
    let line = read_line(stream).await?;
    let detailed = line == b"STATE\n";
    let intent = if detailed {
        Intent::Probe
    } else {
        Intent::decode(&line)?
    };
    let (acknowledgement, mut result) = mpsc::channel(1);
    inbox
        .send(Incoming {
            intent,
            acknowledgement,
        })
        .await
        .map_err(|_| io::ErrorKind::BrokenPipe)?;
    let response = match result.recv().await.unwrap_or(Reply::Busy) {
        Reply::Accepted => reply_line(intent, std::process::id()),
        Reply::Busy => b"BUSY\n".to_vec(),
        Reply::Waiting => b"WAIT\n".to_vec(),
        Reply::Cancelled => b"CANCEL\n".to_vec(),
        Reply::Protected if detailed => b"PROTECTED\n".to_vec(),
        Reply::Protected => reply_line(Intent::Probe, std::process::id()),
    };
    stream.write_all(&response).await?;
    Ok(())
}

fn decode_reply(reply: &[u8], intent: Intent, pid: Option<u32>) -> io::Result<Reply> {
    match reply {
        b"BUSY\n" => return Ok(Reply::Busy),
        b"WAIT\n" => return Ok(Reply::Waiting),
        b"CANCEL\n" => return Ok(Reply::Cancelled),
        b"PROTECTED\n" if intent == Intent::Probe => return Ok(Reply::Protected),
        _ => {}
    }
    let valid = match (intent, pid) {
        (Intent::Probe, _) | (_, Some(_)) => reply == reply_line(intent, pid.unwrap_or(0)),
        (_, None) => reply
            .strip_prefix(b"ACK ")
            .and_then(|line| line.strip_suffix(b"\n"))
            .and_then(|pid| std::str::from_utf8(pid).ok()?.parse::<u32>().ok())
            .is_some_and(|pid| pid != 0),
    };
    if valid {
        Ok(Reply::Accepted)
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_response_even_when_toggle_is_abandoned_or_cloned() {
        for (command, expected) in [
            (b"TOGGLE\n".as_slice(), b"BUSY\n".as_slice()),
            (b"HIDE\n", b"WAIT\n"),
            (b"STATE\n", b"PROTECTED\n"),
            (b"PING\n", b"PONG\n"),
        ] {
            let (mut client, mut server) = tokio::io::duplex(64);
            let (tx, mut inbox) = mpsc::channel(1);
            let serving = async move {
                answer(&mut server, &tx).await.unwrap();
            };
            let send = async {
                client.write_all(command).await.unwrap();
                let incoming = inbox.recv().await.unwrap();
                match incoming.intent {
                    Intent::Toggle => drop(incoming),
                    Intent::Hide => {
                        incoming.clone().waiting();
                        incoming.reply(true);
                    }
                    Intent::Probe => incoming.protected(),
                    _ => panic!("unexpected activation"),
                }
                let mut bytes = Vec::new();
                client.read_to_end(&mut bytes).await.unwrap();
                assert_eq!(bytes, expected);
            };
            tokio::join!(serving, send);
        }
    }

    #[test]
    fn explicit_hide_and_guarded_states() {
        assert_eq!(Intent::decode(b"HIDE\n").unwrap(), Intent::Hide);
        for (line, reply) in [
            (b"WAIT\n".as_slice(), Reply::Waiting),
            (b"CANCEL\n", Reply::Cancelled),
            (b"BUSY\n", Reply::Busy),
        ] {
            assert_eq!(decode_reply(line, Intent::Hide, Some(4)).unwrap(), reply);
            assert!(!reply.accepted());
        }
        assert!(decode_reply(b"ACK 4\n", Intent::Hide, Some(3)).is_err());
        assert!(decode_reply(b"PROTECTED\n", Intent::Probe, Some(4))
            .unwrap()
            .accepted());
        assert!(decode_reply(b"PROTECTED\n", Intent::Hide, Some(4)).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn startup_activation_preserves_each_flag_and_rejects_other_arguments() {
        for system in [false, true] {
            for hidden in [false, true] {
                for enable_automatic in [false, true] {
                    let intent = Intent::Startup(StartupRequest {
                        system,
                        hidden,
                        enable_automatic,
                    });
                    assert_eq!(Intent::decode(intent.as_line().as_ref()).unwrap(), intent);
                }
            }
        }
        assert!(Intent::decode(b"START 012\n").is_err());
        assert!(Intent::decode(b"START --run command\n").is_err());
    }
}
