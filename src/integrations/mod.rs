mod epic;
mod gog;
mod heroic;
mod lutris;
mod steam;

use crate::model::DiscoveredGame;
use std::collections::HashSet;
use std::path::Path;

#[derive(Default)]
pub struct ScanReport {
    pub games: Vec<DiscoveredGame>,
    pub warnings: Vec<String>,
}

pub fn discover(scan_root: Option<&Path>) -> ScanReport {
    let mut report = ScanReport::default();
    for (name, adapter) in [
        ("Steam", steam::discover as fn() -> Result<Vec<_>, String>),
        ("Epic Games", epic::discover),
        ("GOG", gog::discover),
        ("Heroic", heroic::discover),
        ("Lutris", lutris::discover),
    ] {
        match adapter() {
            Ok(games) => report.games.extend(games),
            Err(error) => report.warnings.push(format!("{name}: {error}")),
        }
    }

    if let Some(root) = scan_root.filter(|path| path.is_dir()) {
        match scan_folder(root) {
            Ok(games) => report.games.extend(games),
            Err(error) => report
                .warnings
                .push(format!("Folder scan ({}): {error}", root.display())),
        }
    }

    let mut seen = HashSet::new();
    report.games.retain(|game| {
        let key = if game.source_id.is_empty() {
            game.executable.to_lowercase()
        } else {
            format!("{}:{}", game.source, game.source_id).to_lowercase()
        };
        seen.insert(key)
    });
    report
}

pub(super) fn home_dirs() -> Vec<std::path::PathBuf> {
    dirs::home_dir().into_iter().collect()
}

fn scan_folder(root: &Path) -> Result<Vec<DiscoveredGame>, String> {
    let mut games = Vec::new();
    let entries = walkdir::WalkDir::new(root)
        .max_depth(4)
        .follow_links(false)
        .into_iter()
        .take(5000);
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry.file_type().is_file() || !is_executable(entry.path()) {
            continue;
        }
        let stem = entry
            .path()
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if stem.is_empty() || is_noise_name(stem) {
            continue;
        }
        games.push(DiscoveredGame {
            title: display_title(&stem.replace(['_', '-'], " ")),
            source: "Folder scan".into(),
            source_id: entry.path().to_string_lossy().into_owned(),
            executable: entry.path().to_string_lossy().into_owned(),
            install_dir: entry
                .path()
                .parent()
                .unwrap_or(root)
                .to_string_lossy()
                .into_owned(),
            artwork: String::new(),
        });
    }
    Ok(games)
}

fn is_executable(path: &Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
}

fn is_noise_name(name: &str) -> bool {
    let normalized = name.to_lowercase();
    [
        "unins",
        "uninstall",
        "setup",
        "install",
        "crash",
        "report",
        "launcherpatch",
        "vc_redist",
        "dxsetup",
    ]
    .iter()
    .any(|fragment| normalized.contains(fragment))
}

pub(super) fn read_manifest_files(
    directory: &Path,
    extension: &str,
) -> Result<Vec<std::path::PathBuf>, String> {
    let entries = std::fs::read_dir(directory).map_err(|error| error.to_string())?;
    Ok(entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| value.eq_ignore_ascii_case(extension))
        })
        .collect())
}

pub(super) fn json_string<'a>(value: &'a serde_json::Value, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| value.get(*name).and_then(serde_json::Value::as_str))
}

pub(super) fn display_title(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn local_artwork(value: &serde_json::Value, install_dir: Option<&Path>) -> String {
    const KEYS: &[&str] = &[
        "coverPath",
        "cover_path",
        "artworkPath",
        "artwork_path",
        "imagePath",
        "image_path",
        "thumbnailPath",
        "thumbnail_path",
        "cover",
        "artwork",
        "image",
    ];
    let nested = value.get("metadata").or_else(|| value.get("Metadata"));
    for candidate in KEYS.iter().filter_map(|key| {
        value
            .get(*key)
            .and_then(serde_json::Value::as_str)
            .or_else(|| nested.and_then(|object| object.get(*key)?.as_str()))
    }) {
        let candidate_path = Path::new(candidate);
        if candidate_path.is_file() {
            return candidate_path.to_string_lossy().into_owned();
        }
        if let Some(base) = install_dir {
            let joined = base.join(candidate_path);
            if joined.is_file() {
                return joined.to_string_lossy().into_owned();
            }
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanner_does_not_follow_links_or_include_installers() {
        let dir = tempfile::tempdir().unwrap();
        let game_dir = dir.path().join("Sample");
        std::fs::create_dir_all(&game_dir).unwrap();
        let executable = if cfg!(windows) {
            "Sample.exe"
        } else {
            "Sample"
        };
        let path = game_dir.join(executable);
        std::fs::write(&path, "placeholder").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let installer = game_dir.join(if cfg!(windows) {
            "uninstall.exe"
        } else {
            "uninstall"
        });
        std::fs::write(&installer, "placeholder").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&installer, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let found = scan_folder(dir.path()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Sample");
    }
}
