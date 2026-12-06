use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessSnapshot {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub started_at: u64,
    pub executable: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ProcessIdentity {
    started_at: u64,
    executable: Option<PathBuf>,
}

impl From<&ProcessSnapshot> for ProcessIdentity {
    fn from(process: &ProcessSnapshot) -> Self {
        Self {
            started_at: process.started_at,
            executable: process.executable.clone(),
        }
    }
}

pub struct ProcessMonitor {
    root_pid: Option<u32>,
    root_identity: Option<ProcessIdentity>,
    install_dir: Option<PathBuf>,
    members: HashMap<u32, ProcessIdentity>,
}

impl ProcessMonitor {
    pub fn new(root_pid: Option<u32>, install_dir: Option<PathBuf>) -> Self {
        Self {
            root_pid,
            root_identity: None,
            install_dir: install_dir.map(|path| std::fs::canonicalize(&path).unwrap_or(path)),
            members: HashMap::new(),
        }
    }

    pub fn refresh(&mut self, processes: &[ProcessSnapshot], root_alive: bool) -> bool {
        let current: HashMap<u32, &ProcessSnapshot> = processes
            .iter()
            .map(|process| (process.pid, process))
            .collect();

        self.members.retain(|pid, identity| {
            current
                .get(pid)
                .is_some_and(|process| ProcessIdentity::from(*process) == *identity)
        });

        if let Some(root_pid) = self.root_pid {
            if let Some(root) = current.get(&root_pid) {
                let identity = ProcessIdentity::from(*root);
                if self.root_identity.is_none() && root_alive {
                    self.root_identity = Some(identity.clone());
                }
                if self.root_identity.as_ref() == Some(&identity) {
                    self.members.insert(root_pid, identity);
                }
            }
        }

        if let Some(install_dir) = &self.install_dir {
            for process in processes {
                if process
                    .executable
                    .as_deref()
                    .is_some_and(|executable| path_is_within(executable, install_dir))
                {
                    self.members
                        .insert(process.pid, ProcessIdentity::from(process));
                }
            }
        }

        loop {
            let previous_len = self.members.len();
            for process in processes {
                if process
                    .parent_pid
                    .is_some_and(|parent| self.members.contains_key(&parent))
                {
                    self.members
                        .insert(process.pid, ProcessIdentity::from(process));
                }
            }
            if self.members.len() == previous_len {
                break;
            }
        }

        root_alive
            || self.members.iter().any(|(pid, identity)| {
                current
                    .get(pid)
                    .is_some_and(|process| ProcessIdentity::from(*process) == *identity)
            })
    }
}

fn path_is_within(executable: &Path, install_dir: &Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        let executable = normalize_windows_path(executable);
        let install_dir = normalize_windows_path(install_dir);
        executable
            .strip_prefix(&install_dir)
            .is_some_and(|suffix| suffix.starts_with('/'))
    }
    #[cfg(not(target_os = "windows"))]
    {
        executable.starts_with(install_dir) && executable != install_dir
    }
}

#[cfg(target_os = "windows")]
fn normalize_windows_path(path: &Path) -> String {
    let normalized = path
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase();
    normalized
        .strip_prefix("//?/")
        .unwrap_or(&normalized)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, parent_pid: Option<u32>, started_at: u64) -> ProcessSnapshot {
        ProcessSnapshot {
            pid,
            parent_pid,
            started_at,
            executable: None,
        }
    }

    #[test]
    fn tracks_process_tree_after_launcher_exits() {
        let mut monitor = ProcessMonitor::new(Some(10), None);
        assert!(monitor.refresh(&[process(10, None, 1), process(11, Some(10), 2)], true,));
        assert!(monitor.refresh(&[process(11, Some(1), 2)], false));
        assert!(!monitor.refresh(&[], false));
    }

    #[test]
    fn ignores_reused_process_ids() {
        let mut monitor = ProcessMonitor::new(Some(10), None);
        assert!(monitor.refresh(&[process(10, None, 1)], true));
        assert!(!monitor.refresh(&[process(10, None, 2)], false));
    }

    #[test]
    fn tracks_executables_under_the_install_folder() {
        let root = std::env::current_dir().unwrap();
        let executable = root.join(if cfg!(windows) { "game.exe" } else { "game" });
        let mut monitor = ProcessMonitor::new(None, Some(root));
        assert!(monitor.refresh(
            &[ProcessSnapshot {
                pid: 42,
                parent_pid: None,
                started_at: 4,
                executable: Some(executable),
            }],
            false,
        ));
    }

    #[test]
    fn does_not_track_executables_in_sibling_folders() {
        let root = std::env::current_dir().unwrap();
        let sibling = root
            .parent()
            .unwrap()
            .join(format!(
                "{}-other",
                root.file_name().unwrap().to_string_lossy()
            ))
            .join(if cfg!(windows) { "game.exe" } else { "game" });
        let mut monitor = ProcessMonitor::new(None, Some(root));
        assert!(!monitor.refresh(
            &[ProcessSnapshot {
                pid: 42,
                parent_pid: None,
                started_at: 4,
                executable: Some(sibling),
            }],
            false,
        ));
    }
}
