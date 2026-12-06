use crate::model::DiscoveredGame;
use std::path::PathBuf;

pub fn discover() -> Result<Vec<DiscoveredGame>, String> {
    let mut directories = Vec::new();
    #[cfg(target_os = "windows")]
    if let Some(program_data) = std::env::var_os("PROGRAMDATA") {
        directories.push(PathBuf::from(program_data).join("Epic/EpicGamesLauncher/Data/Manifests"));
    }
    if let Some(home) = super::home_dirs().first() {
        directories.push(home.join(".config/legendary/metadata"));
    }
    let mut games = Vec::new();
    for directory in directories {
        if !directory.is_dir() {
            continue;
        }
        for path in super::read_manifest_files(&directory, "item")? {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            let title =
                super::json_string(&value, &["DisplayName", "displayName", "title", "app_name"]);
            let id = super::json_string(&value, &["AppName", "CatalogItemId", "app_name"]);
            let install = super::json_string(&value, &["InstallLocation", "install_path"]);
            let executable = super::json_string(
                &value,
                &["LaunchExecutable", "executable", "launch_executable"],
            );
            let (Some(title), Some(id), Some(install)) = (title, id, install) else {
                continue;
            };
            if !std::path::Path::new(install).is_dir() {
                continue;
            }
            games.push(DiscoveredGame {
                title: super::display_title(title),
                source: "Epic Games".into(),
                source_id: id.into(),
                executable: executable
                    .map(|relative| {
                        std::path::Path::new(install)
                            .join(relative)
                            .to_string_lossy()
                            .into_owned()
                    })
                    .unwrap_or_default(),
                install_dir: install.into(),
                artwork: super::local_artwork(&value, Some(std::path::Path::new(install))),
            });
        }
    }
    Ok(games)
}
