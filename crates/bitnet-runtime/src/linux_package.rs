#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Profile {
    Full,
    Lite,
    LegacySystem,
}

pub(crate) const PROFILE: Profile = match option_env!("BITNET_LINUX_PACKAGE_PROFILE") {
    None => Profile::Full,
    Some(value) => match value.as_bytes() {
        b"full" => Profile::Full,
        b"lite" => Profile::Lite,
        b"legacy-system" => Profile::LegacySystem,
        _ => panic!("BITNET_LINUX_PACKAGE_PROFILE must be full, lite or legacy-system"),
    },
};

impl Profile {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Lite => "lite",
            Self::LegacySystem => "legacy-system",
        }
    }

    pub(crate) const fn system_service(self) -> bool {
        !matches!(self, Self::Lite)
    }

    pub(crate) const fn signed_updates(self) -> bool {
        matches!(self, Self::Full)
    }
}
