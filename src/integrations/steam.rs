use crate::model::DiscoveredGame;
use std::path::{Path, PathBuf};

pub fn discover() -> Result<Vec<DiscoveredGame>, String> {
    let mut roots = Vec::new();
    if let Some(home) = super::home_dirs().first() {
        roots.push(home.join(".steam/steam"));
        roots.push(home.join(".local/share/Steam"));
    }
    #[cfg(target_os = "windows")]
    {
        for key in ["PROGRAMFILES(X86)", "PROGRAMFILES"] {
            if let Some(base) = std::env::var_os(key) {
                roots.push(PathBuf::from(base).join("Steam"));
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            roots.push(PathBuf::from(local).join("Steam"));
        }
    }
    roots.sort();
    roots.dedup();
    let mut libraries = roots.clone();
    for root in &roots {
        let file = root.join("steamapps/libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(file) {
            libraries.extend(
                text.lines()
                    .filter_map(|line| quoted_values(line).last().cloned())
                    .filter(|value| {
                        value.contains(':') || value.contains('\\') || value.starts_with('/')
                    })
                    .map(PathBuf::from),
            );
        }
    }

    let mut games = Vec::new();
    for library in libraries {
        let manifests = library.join("steamapps");
        if !manifests.is_dir() {
            continue;
        }
        for manifest in super::read_manifest_files(&manifests, "acf")? {
            let Ok(text) = std::fs::read_to_string(&manifest) else {
                continue;
            };
            let fields = parse_key_values(&text);
            let (Some(id), Some(name), Some(install_dir)) = (
                fields.get("appid"),
                fields.get("name"),
                fields.get("installdir"),
            ) else {
                continue;
            };
            let directory = manifests.join("common").join(install_dir);
            games.push(DiscoveredGame {
                title: name.clone(),
                source: "Steam".into(),
                source_id: id.clone(),
                executable: format!("steam://run/{id}"),
                install_dir: directory.to_string_lossy().into_owned(),
            });
        }
    }
    Ok(games)
}

fn quoted_values(line: &str) -> Vec<String> {
    line.split('"')
        .enumerate()
        .filter(|(index, _)| index % 2 == 1)
        .map(|(_, part)| part.to_string())
        .collect()
}

fn parse_key_values(text: &str) -> std::collections::HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let fields = quoted_values(line);
            (fields.len() >= 2).then(|| (fields[0].clone(), fields[1].clone()))
        })
        .collect()
}

#[allow(dead_code)]
fn is_manifest_under(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steam_manifest_identity_and_install_directory() {
        let manifest = "\"AppState\"\n{\n \"appid\" \"570\"\n \"name\" \"Dota 2\"\n \"installdir\" \"dota 2 beta\"\n}";
        let values = parse_key_values(manifest);
        assert_eq!(values.get("appid").map(String::as_str), Some("570"));
        assert_eq!(values.get("name").map(String::as_str), Some("Dota 2"));
        assert_eq!(
            values.get("installdir").map(String::as_str),
            Some("dota 2 beta")
        );
    }
}
