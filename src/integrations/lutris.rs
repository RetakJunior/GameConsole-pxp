use crate::model::DiscoveredGame;
use std::path::PathBuf;

pub fn discover() -> Result<Vec<DiscoveredGame>, String> {
    let mut directories = Vec::new();
    if let Some(home) = super::home_dirs().first() {
        directories.push(home.join(".local/share/lutris/games"));
        directories.push(home.join(".config/lutris/games"));
    }
    let mut games = Vec::new();
    for directory in directories {
        if !directory.is_dir() {
            continue;
        }
        for path in super::read_manifest_files(&directory, "yml")?
            .into_iter()
            .chain(super::read_manifest_files(&directory, "yaml")?)
        {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
                continue;
            };
            let title = value
                .get("name")
                .and_then(serde_yaml::Value::as_str)
                .or_else(|| path.file_stem().and_then(|stem| stem.to_str()));
            let Some(title) = title else {
                continue;
            };
            let game = value.get("game");
            let executable = game
                .and_then(|entry| entry.get("exe"))
                .and_then(serde_yaml::Value::as_str)
                .unwrap_or_default();
            let install = game
                .and_then(|entry| entry.get("directory"))
                .and_then(serde_yaml::Value::as_str)
                .unwrap_or_default();
            let id = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(title);
            games.push(DiscoveredGame {
                title: super::display_title(title),
                source: "Lutris".into(),
                source_id: id.into(),
                executable: if executable.is_empty() {
                    String::new()
                } else {
                    PathBuf::from(executable).to_string_lossy().into_owned()
                },
                install_dir: install.into(),
                artwork: local_artwork(&value, install),
            });
        }
    }
    Ok(games)
}

fn local_artwork(value: &serde_yaml::Value, install_dir: &str) -> String {
    let game = value.get("game");
    for candidate in ["cover", "cover_path", "artwork", "icon", "icon_path"]
        .iter()
        .filter_map(|key| {
            value
                .get(*key)
                .and_then(serde_yaml::Value::as_str)
                .or_else(|| {
                    game.and_then(|game| game.get(*key))
                        .and_then(serde_yaml::Value::as_str)
                })
        })
    {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return path.to_string_lossy().into_owned();
        }
        let relative = PathBuf::from(install_dir).join(path);
        if relative.is_file() {
            return relative.to_string_lossy().into_owned();
        }
    }
    String::new()
}
