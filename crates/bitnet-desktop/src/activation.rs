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

#[derive(Clone, Debug)]
pub struct Incoming {
    pub intent: Intent,
    acknowledgement: mpsc::Sender<bool>,
}

impl Incoming {
    pub fn reply(self, accepted: bool) {
        let _ = self.acknowledgement.try_send(accepted);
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
    native::request(role, intent, preview)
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
    let intent = Intent::decode(&read_line(stream).await?)?;
    let (acknowledgement, mut result) = mpsc::channel(1);
    inbox
        .send(Incoming {
            intent,
            acknowledgement,
        })
        .await
        .map_err(|_| io::ErrorKind::BrokenPipe)?;
    let accepted = result.recv().await.ok_or(io::ErrorKind::BrokenPipe)?;
    let response = if accepted {
        reply_line(intent, std::process::id())
    } else {
        b"BUSY\n".to_vec()
    };
    stream.write_all(&response).await?;
    Ok(())
}

fn decode_reply(reply: &[u8], intent: Intent, pid: Option<u32>) -> io::Result<bool> {
    if reply == b"BUSY\n" {
        return Ok(false);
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
        Ok(true)
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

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
