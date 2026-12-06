// Ported from bezel-theme 0.1.4 (MIT), `appearance.rs`: the user's choice of appearance
// and nothing else of that module. See THIRD_PARTY_NOTICES.md.
use serde::{Deserialize, Serialize};

/// The appearance selected by Sirio's appearance setting: follow the system, or pin light or
/// dark.
///
/// Named beside [`crate::Appearance`] (the *resolved* one). The database does not store it
/// through serde: `sirio_persistence::AppearanceMode` carries the stored strings, and
/// `sirio`'s `main.rs` holds the one conversion between the two enums.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeMode {
    /// Follow the OS. The default.
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    /// Menu and label text.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];
}
