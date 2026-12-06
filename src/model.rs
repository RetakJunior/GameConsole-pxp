use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Game {
    pub id: i64,
    pub title: String,
    pub source: String,
    pub source_id: String,
    pub executable: String,
    pub launch_args: String,
    pub install_dir: String,
    pub artwork: String,
    pub title_override: bool,
    pub artwork_override: bool,
    pub playtime_seconds: i64,
    pub last_played: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preferences {
    pub search: String,
    pub sort: String,
    pub source_filter: String,
    pub grid: bool,
    pub dark_theme: bool,
    pub scan_root: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            search: String::new(),
            sort: "Title".into(),
            source_filter: String::new(),
            grid: true,
            dark_theme: true,
            scan_root: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct DiscoveredGame {
    pub title: String,
    pub source: String,
    pub source_id: String,
    pub executable: String,
    pub install_dir: String,
    pub artwork: String,
}

impl From<DiscoveredGame> for Game {
    fn from(game: DiscoveredGame) -> Self {
        Self {
            title: game.title,
            source: game.source,
            source_id: game.source_id,
            executable: game.executable,
            install_dir: game.install_dir,
            artwork: game.artwork,
            ..Self::default()
        }
    }
}
