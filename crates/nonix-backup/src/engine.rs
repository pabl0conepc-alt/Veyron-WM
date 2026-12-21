use std::fs;
use std::path::Path;
use std::process::Command;

use chrono::Local;

use crate::config::{BackupConfig, BackupMethod};

pub fn create_snapshot(label: Option<&str>) -> Result<(), String> {
    let config = BackupConfig::load();
    let timestamp = Local::now().format("%Y%m%d-%H%M%S");
    let name = match label {
        Some(l) => format!("{timestamp}-{l}"),
        None => timestamp.to_string(),
    };

    fs::create_dir_all(&config.snapshot_dir).map_err(|e| e.to_string())?;

    match config.method {
        BackupMethod::Btrfs => btrfs_create(&config, &name),
        BackupMethod::Rsync => rsync_create(&config, &name),
    }
}

pub fn list_snapshots() -> Result<(), String> {
    let config = BackupConfig::load();
    let dir = &config.snapshot_dir;

    if !dir.exists() {
        println!("No snapshots found.");
        return Ok(());
    }

    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .collect();

    entries.sort_by_key(|e| e.file_name());

    if entries.is_empty() {
        println!("No snapshots found.");
    } else {
        println!("{:<30} {:>10}", "SNAPSHOT", "METHOD");
        for entry in &entries {
            let name = entry.file_name();
            let method = if config.method == BackupMethod::Btrfs {
                "btrfs"
            } else {
                "rsync"
            };
            println!("{:<30} {:>10}", name.to_string_lossy(), method);
        }
        println!("\n{} snapshot(s)", entries.len());
    }

    Ok(())
}

pub fn restore_snapshot(id: &str) -> Result<(), String> {
    let config = BackupConfig::load();
    let snap_path = config.snapshot_dir.join(id);

    if !snap_path.exists() {
        return Err(format!("Snapshot '{id}' not found"));
    }

    match config.method {
        BackupMethod::Btrfs => btrfs_restore(&snap_path),
        BackupMethod::Rsync => rsync_restore(&config, &snap_path),
    }
}

pub fn delete_snapshot(id: &str) -> Result<(), String> {
    let config = BackupConfig::load();
    let snap_path = config.snapshot_dir.join(id);

    if !snap_path.exists() {
        return Err(format!("Snapshot '{id}' not found"));
    }

    match config.method {
        BackupMethod::Btrfs => {
            run_cmd("btrfs", &["subvolume", "delete", &snap_path.to_string_lossy()])
        }
        BackupMethod::Rsync => {
            fs::remove_dir_all(&snap_path).map_err(|e| e.to_string())
        }
    }
}

pub fn auto_snapshot() -> Result<(), String> {
    let config = BackupConfig::load();

    // Rotate: delete oldest if at max
    if config.snapshot_dir.exists() {
        let mut entries: Vec<_> = fs::read_dir(&config.snapshot_dir)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .collect();

        entries.sort_by_key(|e| e.file_name());

        while entries.len() >= config.max_snapshots {
            if let Some(oldest) = entries.first() {
                let name = oldest.file_name().to_string_lossy().to_string();
                delete_snapshot(&name)?;
                entries.remove(0);
            }
        }
    }

    create_snapshot(Some("auto"))
}

fn btrfs_create(config: &BackupConfig, name: &str) -> Result<(), String> {
    let dest = config.snapshot_dir.join(name);
    run_cmd("btrfs", &["subvolume", "snapshot", "/", &dest.to_string_lossy()])
}

fn btrfs_restore(snap_path: &Path) -> Result<(), String> {
    eprintln!("Btrfs restore: this will replace / with snapshot at next boot.");
    eprintln!("Snapshot: {}", snap_path.display());
    run_cmd("btrfs", &[
        "subvolume", "snapshot", &snap_path.to_string_lossy(), "/@nonix-restore",
    ])?;
    eprintln!("Restore subvolume created. Update bootloader to boot from @nonix-restore.");
    Ok(())
}

fn rsync_create(config: &BackupConfig, name: &str) -> Result<(), String> {
    let dest = config.snapshot_dir.join(name);
    fs::create_dir_all(&dest).map_err(|e| e.to_string())?;

    let mut args = vec![
        "-aAXH".to_string(),
        "--delete".to_string(),
        "--info=progress2".to_string(),
    ];

    for excl in &config.rsync_exclude {
        args.push(format!("--exclude={excl}"));
    }

    args.push("/".to_string());
    args.push(dest.to_string_lossy().to_string());

    let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    run_cmd("rsync", &args_ref)
}

fn rsync_restore(config: &BackupConfig, snap_path: &Path) -> Result<(), String> {
    eprintln!("Rsync restore from {}", snap_path.display());

    let mut args = vec![
        "-aAXH".to_string(),
        "--delete".to_string(),
        "--info=progress2".to_string(),
    ];

    for excl in &config.rsync_exclude {
        args.push(format!("--exclude={excl}"));
    }

    args.push(format!("{}/", snap_path.to_string_lossy()));
    args.push("/".to_string());

    let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    run_cmd("rsync", &args_ref)
}

fn run_cmd(program: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|e| format!("{program}: {e}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} exited with {status}"))
    }
}
