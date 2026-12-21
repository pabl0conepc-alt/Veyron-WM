//! nonixinstall: the Nonix system installer.
//!
//! Artix-based, TUI, with guided (nonixinstall) and manual modes.
//! Auto-starts on live boot, asks which mode, then walks through
//! partitioning, base install, software selection, and configuration.

mod config;
mod install;
mod partition;
mod software;
mod ui;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(run())?;
    Ok(())
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    ui::show_banner();

    let mode = ui::ask_mode().await?;

    match mode {
        InstallMode::Guided => guided_install().await,
        InstallMode::Manual => {
            eprintln!("Dropping to shell. Run 'nonixinstall' again for guided mode.");
            std::process::Command::new("/bin/zsh")
                .status()
                .map_err(|e| e.to_string())?;
            Ok(())
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum InstallMode {
    Guided,
    Manual,
}

async fn guided_install() -> Result<(), Box<dyn std::error::Error>> {
    // Step 1: Keyboard layout
    let keymap = ui::ask_keymap().await?;

    // Step 2: Partitioning
    let disk_config = partition::interactive_partition().await?;

    // Step 3: Install config
    let mut install_config = config::InstallConfig::new();
    install_config.keymap = keymap;
    install_config.disk = disk_config;

    // Step 4: Hostname and user
    install_config.hostname = ui::ask_input("Hostname", "nonix").await?;
    install_config.username = ui::ask_input("Username", "").await?;
    install_config.password = ui::ask_password("Password").await?;

    // Step 5: Encryption
    install_config.encrypt = ui::ask_yes_no("Enable disk encryption (LUKS)?").await?;
    if install_config.encrypt {
        install_config.luks_password = ui::ask_password("LUKS password").await?;
    }

    // Step 6: Software selection
    install_config.packages = software::select_packages().await?;

    // Step 7: Confirm
    ui::show_summary(&install_config);
    if !ui::ask_yes_no("Proceed with installation?").await? {
        eprintln!("Installation cancelled.");
        return Ok(());
    }

    // Step 8: Install
    install::run_install(&install_config).await?;

    eprintln!("\nInstallation complete. Remove the boot media and reboot.");
    Ok(())
}
