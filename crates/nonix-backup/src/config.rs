use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct BackupConfig {
    pub method: BackupMethod,
    pub snapshot_dir: PathBuf,
    pub max_snapshots: usize,
    pub rsync_exclude: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BackupMethod {
    Btrfs,
    Rsync,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            method: detect_method(),
            snapshot_dir: PathBuf::from("/.nonix-snapshots"),
            max_snapshots: 10,
            rsync_exclude: vec![
                "/dev/*".into(),
                "/proc/*".into(),
                "/sys/*".into(),
                "/tmp/*".into(),
                "/run/*".into(),
                "/mnt/*".into(),
                "/media/*".into(),
                "/lost+found".into(),
                "/.nonix-snapshots/*".into(),
            ],
        }
    }
}

impl BackupConfig {
    pub fn load() -> Self {
        let path = Path::new("/etc/nonix/backup.toml");
        if path.exists() {
            let content = std::fs::read_to_string(path).unwrap_or_default();
            toml::from_str(&content).unwrap_or_default()
        } else {
            Self::default()
        }
    }
}

fn detect_method() -> BackupMethod {
    let output = std::process::Command::new("findmnt")
        .args(["-n", "-o", "FSTYPE", "/"])
        .output();

    match output {
        Ok(o) if String::from_utf8_lossy(&o.stdout).trim() == "btrfs" => BackupMethod::Btrfs,
        _ => BackupMethod::Rsync,
    }
}
