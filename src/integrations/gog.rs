use crate::model::DiscoveredGame;
use std::path::PathBuf;

pub fn discover() -> Result<Vec<DiscoveredGame>, String> {
    let mut directories = Vec::new();
    if let Some(home) = super::home_dirs().first() {
        directories.push(home.join(".config/heroic/gog_store"));
    }
    #[cfg(target_os = "windows")]
    if let Some(program_data) = std::env::var_os("PROGRAMDATA") {
        directories.push(PathBuf::from(program_data).join("GOG.com/Galaxy/storage/products"));
    }

    let mut games = Vec::new();
    for directory in directories {
        if !directory.is_dir() {
            continue;
        }
        for path in super::read_manifest_files(&directory, "json")? {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            let title = super::json_string(&value, &["title", "gameTitle", "name"]);
            let id = super::json_string(&value, &["id", "gameId", "productId"]);
            let (Some(title), Some(id)) = (title, id) else {
                continue;
            };
            let install =
                super::json_string(&value, &["install_path", "installPath", "installationPath"])
                    .unwrap_or_default();
            if !install.is_empty() && !PathBuf::from(install).is_dir() {
                continue;
            }
            let executable = super::json_string(
                &value,
                &["executable", "launchCommand", "launch_executable"],
            )
            .unwrap_or_default();
            games.push(DiscoveredGame {
                title: super::display_title(title),
                source: "GOG".into(),
                source_id: id.into(),
                executable: if executable.is_empty() {
                    String::new()
                } else {
                    PathBuf::from(install)
                        .join(executable)
                        .to_string_lossy()
                        .into_owned()
                },
                install_dir: install.into(),
                artwork: super::local_artwork(&value, Some(&PathBuf::from(install))),
            });
        }
    }
    Ok(games)
}
