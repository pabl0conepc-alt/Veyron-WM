//! nonix-backup: snapshot and restore tool for Nonix.
//!
//! Supports btrfs snapshots (preferred) and rsync-based fallback.

mod config;
mod engine;

use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.is_empty() {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let result = match args[0].as_str() {
        "create" => engine::create_snapshot(args.get(1).map(|s| s.as_str())),
        "list" => engine::list_snapshots(),
        "restore" => match args.get(1) {
            Some(id) => engine::restore_snapshot(id),
            None => {
                eprintln!("Usage: nonix-backup restore <snapshot-id>");
                return ExitCode::FAILURE;
            }
        },
        "delete" => match args.get(1) {
            Some(id) => engine::delete_snapshot(id),
            None => {
                eprintln!("Usage: nonix-backup delete <snapshot-id>");
                return ExitCode::FAILURE;
            }
        },
        "auto" => engine::auto_snapshot(),
        _ => {
            print_usage();
            return ExitCode::FAILURE;
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    eprintln!(
        "nonix-backup — Nonix snapshot manager

USAGE:
    nonix-backup create [label]    Create a snapshot (optional label)
    nonix-backup list              List all snapshots
    nonix-backup restore <id>      Restore a snapshot
    nonix-backup delete <id>       Delete a snapshot
    nonix-backup auto              Create auto snapshot (for pacman hooks)"
    );
}
