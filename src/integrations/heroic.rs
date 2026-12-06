use crate::model::DiscoveredGame;
use std::path::PathBuf;

pub fn discover() -> Result<Vec<DiscoveredGame>, String> {
    let mut directories = Vec::new();
    if let Some(home) = super::home_dirs().first() {
        directories.push(home.join(".config/heroic/store_cache"));
        directories.push(home.join(".config/heroic/legendaryConfig"));
    }
    #[cfg(target_os = "windows")]
    if let Some(app_data) = std::env::var_os("APPDATA") {
        directories.push(PathBuf::from(app_data).join("heroic/store_cache"));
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
            let title = super::json_string(&value, &["title", "app_title", "name"]);
            let id = super::json_string(&value, &["app_name", "appName", "id"]);
            let (Some(title), Some(id)) = (title, id) else {
                continue;
            };
            let install =
                super::json_string(&value, &["install_path", "installPath"]).unwrap_or_default();
            games.push(DiscoveredGame {
                title: title.into(),
                source: "Heroic".into(),
                source_id: id.into(),
                executable: super::json_string(
                    &value,
                    &["executable", "launch_executable", "launchExecutable"],
                )
                .unwrap_or_default()
                .into(),
                install_dir: install.into(),
            });
        }
    }
    Ok(games)
}
