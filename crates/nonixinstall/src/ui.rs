use std::io::{self, BufRead, Write};

use crate::InstallMode;

const BANNER: &str = r#"
    ╔══════════════════════════════════════════════╗
    ║                                              ║
    ║     ███╗   ██╗ ██████╗ ███╗   ██╗██╗██╗  ██╗║
    ║     ████╗  ██║██╔═══██╗████╗  ██║██║╚██╗██╔╝║
    ║     ██╔██╗ ██║██║   ██║██╔██╗ ██║██║ ╚███╔╝ ║
    ║     ██║╚██╗██║██║   ██║██║╚██╗██║██║ ██╔██╗ ║
    ║     ██║ ╚████║╚██████╔╝██║ ╚████║██║██╔╝ ██╗║
    ║     ╚═╝  ╚═══╝ ╚═════╝ ╚═╝  ╚═══╝╚═╝╚═╝  ╚═╝║
    ║                                              ║
    ║          Nonix System Installer              ║
    ║          Performance · Customization          ║
    ╚══════════════════════════════════════════════╝
"#;

pub fn show_banner() {
    eprintln!("{BANNER}");
}

pub async fn ask_mode() -> Result<InstallMode, Box<dyn std::error::Error>> {
    eprintln!("Select installation mode:");
    eprintln!("  1. Guided (nonixinstall) — recommended");
    eprintln!("  2. Manual — drop to shell");
    eprint!("\nChoice [1]: ");
    io::stderr().flush()?;

    let line = read_line()?;
    match line.trim() {
        "2" => Ok(InstallMode::Manual),
        _ => Ok(InstallMode::Guided),
    }
}

pub async fn ask_keymap() -> Result<String, Box<dyn std::error::Error>> {
    ask_input("Keyboard layout", "us").await
}

pub async fn ask_input(prompt: &str, default: &str) -> Result<String, Box<dyn std::error::Error>> {
    if default.is_empty() {
        eprint!("{prompt}: ");
    } else {
        eprint!("{prompt} [{default}]: ");
    }
    io::stderr().flush()?;

    let line = read_line()?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        Ok(default.to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

pub async fn ask_password(prompt: &str) -> Result<String, Box<dyn std::error::Error>> {
    eprint!("{prompt}: ");
    io::stderr().flush()?;
    // In a real implementation, disable echo here
    let line = read_line()?;
    Ok(line.trim().to_string())
}

pub async fn ask_yes_no(prompt: &str) -> Result<bool, Box<dyn std::error::Error>> {
    eprint!("{prompt} [y/N]: ");
    io::stderr().flush()?;

    let line = read_line()?;
    Ok(matches!(line.trim().to_lowercase().as_str(), "y" | "yes"))
}

pub fn show_summary(config: &crate::config::InstallConfig) {
    eprintln!("\n╔═══ Installation Summary ═══╗");
    eprintln!("  Keymap:     {}", config.keymap);
    eprintln!("  Hostname:   {}", config.hostname);
    eprintln!("  Username:   {}", config.username);
    eprintln!("  Disk:       {}", config.disk.device);
    eprintln!("  EFI:        {}", config.disk.efi_part);
    eprintln!("  Root:       {}", config.disk.root_part);
    eprintln!("  Btrfs:      {}", config.disk.use_btrfs);
    eprintln!("  Encrypted:  {}", config.encrypt);
    eprintln!("  Packages:   {} extra", config.packages.len());
    if !config.packages.is_empty() {
        eprintln!("              {}", config.packages.join(", "));
    }
    eprintln!("╚════════════════════════════╝");
}

fn read_line() -> Result<String, Box<dyn std::error::Error>> {
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    Ok(line)
}
