//! nonix-drivers: hardware driver manager for Nonix.
//!
//! Detects GPU, Wi-Fi, and Bluetooth hardware and provides guided
//! installation of the correct drivers via pacman/paru.

mod detect;
mod ui;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(run())?;
    Ok(())
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let hardware = detect::scan_hardware().await?;

    if std::env::args().any(|a| a == "--auto") {
        for rec in &hardware {
            if let Some(cmd) = &rec.install_command {
                eprintln!("Installing: {} ({})", rec.name, rec.driver);
                let status = tokio::process::Command::new("sh")
                    .args(["-c", cmd])
                    .status()
                    .await?;
                if !status.success() {
                    eprintln!("Warning: failed to install {}", rec.driver);
                }
            }
        }
        return Ok(());
    }

    ui::interactive(&hardware).await
}
