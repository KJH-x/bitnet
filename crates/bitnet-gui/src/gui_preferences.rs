use bitnet_core::{AppError, ErrorCode, Scope};
use serde::{Deserialize, Serialize};

const FILE: &str = "gui-preferences.json";
const DIRECTORY: &str = "desktop";
const GEOMETRY_FILE: &str = "window-geometry.json";

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct Geometry {
    position: Option<(f32, f32)>,
    size: (f32, f32),
    maximized: bool,
    #[serde(default)]
    pub(crate) page: Option<super::Page>,
}

impl Geometry {
    pub(crate) fn new(
        position: Option<iced::Point>,
        size: iced::Size,
        maximized: bool,
        page: super::Page,
    ) -> Self {
        Self {
            position: position.map(|position| (position.x, position.y)),
            size: (size.width, size.height),
            maximized,
            page: Some(page),
        }
    }

    pub(crate) fn apply(self, settings: &mut iced::window::Settings) {
        let (width, height) = self.size;
        if (840.0..=8192.0).contains(&width) && (600.0..=8192.0).contains(&height) {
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
                page: geometry.page,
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

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    show_advanced: bool,
}

pub(crate) fn show_advanced() -> bool {
    bitnet_platform::paths(Scope::User)
        .ok()
        .and_then(|paths| {
            bitnet_platform::read_private_file(&paths.data_dir.join(DIRECTORY).join(FILE)).ok()?
        })
        .and_then(|data| serde_json::from_slice::<Preferences>(&data).ok())
        .unwrap_or_default()
        .show_advanced
}

pub(crate) fn set_show_advanced(show_advanced: bool) -> Result<(), AppError> {
    let paths = bitnet_platform::paths(Scope::User)?;
    let directory = paths.data_dir.join(DIRECTORY);
    let encoded = serde_json::to_vec(&Preferences { show_advanced })
        .map_err(|_| AppError::new(ErrorCode::Internal, "Could not encode desktop preferences"))?;
    bitnet_platform::prepare_private_directory(&directory)?;
    bitnet_platform::write_private_file(&directory.join(FILE), &encoded)
}
