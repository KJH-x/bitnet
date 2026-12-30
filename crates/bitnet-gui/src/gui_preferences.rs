use bitnet_core::{AppError, ErrorCode, Scope};
use serde::{Deserialize, Serialize};

const DIRECTORY: &str = "desktop";
const GEOMETRY_FILE: &str = "window-geometry.json";

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct Geometry {
    position: Option<(f32, f32)>,
    size: (f32, f32),
    maximized: bool,
    #[serde(default)]
    compact: bool,
}

impl Geometry {
    pub(crate) fn new(
        position: Option<iced::Point>,
        size: iced::Size,
        maximized: bool,
        compact: bool,
    ) -> Self {
        Self {
            position: position.map(|position| (position.x, position.y)),
            size: (size.width, size.height),
            maximized,
            compact,
        }
    }

    pub(crate) fn compact(self) -> bool {
        self.compact
    }

    pub(crate) fn apply(self, settings: &mut iced::window::Settings) {
        let (width, height) = self.size;
        if (settings.min_size.map_or(860., |s| s.width)..=8192.0).contains(&width)
            && (settings.min_size.map_or(600., |s| s.height)..=8192.0).contains(&height)
        {
            settings.size = iced::Size::new(width, height);
        }
        if let Some((x, y)) = self.position {
            if x.is_finite() && y.is_finite() {
                settings.position = iced::window::Position::Specific(iced::Point::new(x, y));
            }
        }
        settings.maximized = self.maximized;
    }
}

pub(crate) fn read_geometry() -> Option<Geometry> {
    let paths = bitnet_platform::paths(Scope::User).ok()?;
    let data =
        bitnet_platform::read_private_file(&paths.data_dir.join(DIRECTORY).join(GEOMETRY_FILE))
            .ok()??;
    serde_json::from_slice(&data).ok()
}

pub(crate) fn save_geometry(geometry: Geometry) -> Result<(), AppError> {
    let paths = bitnet_platform::paths(Scope::User)?;
    let directory = paths.data_dir.join(DIRECTORY);
    // The currently maximized bounds should not become the next normal size.
    let geometry = if geometry.maximized {
        match read_geometry() {
            Some(previous) => Geometry {
                maximized: true,
                compact: geometry.compact,
                ..previous
            },
            None => Geometry {
                size: (1120.0, 780.0),
                position: None,
                ..geometry
            },
        }
    } else {
        geometry
    };
    let data = serde_json::to_vec(&geometry)
        .map_err(|_| AppError::new(ErrorCode::Internal, "Could not encode window geometry"))?;
    bitnet_platform::prepare_private_directory(&directory)?;
    bitnet_platform::write_private_file(&directory.join(GEOMETRY_FILE), &data)
}

pub(crate) fn show_all_events() -> bool {
    bitnet_platform::paths(Scope::User)
        .ok()
        .and_then(|paths| {
            bitnet_platform::read_private_file(&paths.data_dir.join(DIRECTORY).join("event-filter"))
                .ok()
                .flatten()
        })
        .is_some_and(|data| data == b"all")
}
pub(crate) fn save_event_filter(all: bool) -> Result<(), AppError> {
    let dir = bitnet_platform::paths(Scope::User)?
        .data_dir
        .join(DIRECTORY);
    bitnet_platform::prepare_private_directory(&dir)?;
    bitnet_platform::write_private_file(
        &dir.join("event-filter"),
        if all { b"all" } else { b"issues" },
    )
}

pub(crate) fn alternate_adapters() -> bool {
    bitnet_platform::paths(Scope::User)
        .ok()
        .and_then(|paths| {
            bitnet_platform::read_private_file(
                &paths.data_dir.join(DIRECTORY).join("alternate-adapters"),
            )
            .ok()
            .flatten()
        })
        .is_some_and(|data| data == b"show")
}

pub(crate) fn save_alternate_adapters(show: bool) -> Result<(), AppError> {
    let dir = bitnet_platform::paths(Scope::User)?
        .data_dir
        .join(DIRECTORY);
    bitnet_platform::prepare_private_directory(&dir)?;
    bitnet_platform::write_private_file(
        &dir.join("alternate-adapters"),
        if show { b"show" } else { b"hide" },
    )
}

// Reopening the desktop may briefly reuse the badge. Never serialize a
// browser name, profile, policy, endpoint or the inspection report itself.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserBadge {
    checked: u64,
    readable: usize,
    detected: usize,
}

const BROWSER_BADGE: &str = "browser-counts.json";

fn decode_badge(data: &[u8], now: u64, interval: u64) -> Option<(usize, usize)> {
    let badge: BrowserBadge = serde_json::from_slice(data).ok()?;
    if now.checked_sub(badge.checked)? >= interval.min(300)
        || badge.readable > badge.detected
        || badge.detected > 5
    {
        return None;
    }
    Some((badge.readable, badge.detected))
}

pub(super) fn browser_counts(interval: u64) -> Option<(usize, usize)> {
    let file = bitnet_platform::paths(Scope::User)
        .ok()?
        .data_dir
        .join(DIRECTORY)
        .join(BROWSER_BADGE);
    let data = bitnet_platform::read_private_file(&file).ok()??;
    decode_badge(&data, bitnet_core::now_secs(), interval)
}

pub(super) fn save_browser_counts((readable, detected): (usize, usize)) -> Result<(), AppError> {
    let directory = bitnet_platform::paths(Scope::User)?
        .data_dir
        .join(DIRECTORY);
    let data = serde_json::to_vec(&BrowserBadge {
        checked: bitnet_core::now_secs(),
        readable,
        detected,
    })
    .map_err(|_| AppError::new(ErrorCode::Internal, "Could not encode browser counts"))?;
    bitnet_platform::prepare_private_directory(&directory)?;
    bitnet_platform::write_private_file(&directory.join(BROWSER_BADGE), &data)
}

#[test]
fn browser_badge_expires_and_rejects_bad_or_future_counts() {
    let badge = br#"{"checked":100,"readable":1,"detected":2}"#;
    assert_eq!(decode_badge(badge, 129, 30), Some((1, 2)));
    for (now, interval) in [(99, 30), (130, 30), (400, 86400)] {
        assert_eq!(decode_badge(badge, now, interval), None);
    }
    for invalid in [
        b"{}".as_slice(),
        br#"{"checked":100,"readable":2,"detected":1}"#,
        br#"{"checked":100,"readable":0,"detected":6}"#,
    ] {
        assert_eq!(decode_badge(invalid, 101, 300), None);
    }
}
