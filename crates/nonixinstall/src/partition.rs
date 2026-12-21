use std::process::Command;

#[derive(Debug, Default)]
pub struct DiskConfig {
    pub device: String,
    pub efi_part: String,
    pub root_part: String,
    pub swap_size_mb: u64,
    pub use_btrfs: bool,
}

pub async fn interactive_partition() -> Result<DiskConfig, Box<dyn std::error::Error>> {
    // Show available disks
    eprintln!("\nAvailable disks:");
    let output = Command::new("lsblk")
        .args(["-d", "-o", "NAME,SIZE,MODEL", "-n"])
        .output()?;
    eprintln!("{}", String::from_utf8_lossy(&output.stdout));

    let device = crate::ui::ask_input("Target disk (e.g. /dev/sda, /dev/nvme0n1)", "").await?;

    let auto = crate::ui::ask_yes_no("Auto-partition? (WARNING: erases the disk)").await?;

    if auto {
        auto_partition(&device).await
    } else {
        eprintln!("Manual partitioning: use another terminal to partition, then enter paths.");
        let efi = crate::ui::ask_input("EFI partition (e.g. /dev/sda1)", "").await?;
        let root = crate::ui::ask_input("Root partition (e.g. /dev/sda2)", "").await?;
        let use_btrfs = crate::ui::ask_yes_no("Format root as btrfs? (recommended for snapshots)").await?;

        Ok(DiskConfig {
            device,
            efi_part: efi,
            root_part: root,
            swap_size_mb: 0,
            use_btrfs,
        })
    }
}

async fn auto_partition(device: &str) -> Result<DiskConfig, Box<dyn std::error::Error>> {
    eprintln!("Auto-partitioning {device}...");

    let is_nvme = device.contains("nvme");
    let p = if is_nvme { "p" } else { "" };

    // GPT table, 512MB EFI, rest for root
    run("sgdisk", &["-Z", device])?;
    run("sgdisk", &["-n", "1:0:+512M", "-t", "1:ef00", device])?;
    run("sgdisk", &["-n", "2:0:0", "-t", "2:8300", device])?;

    let efi_part = format!("{device}{p}1");
    let root_part = format!("{device}{p}2");

    // Format
    run("mkfs.fat", &["-F32", &efi_part])?;
    run("mkfs.btrfs", &["-f", &root_part])?;

    Ok(DiskConfig {
        device: device.to_string(),
        efi_part,
        root_part,
        swap_size_mb: 0,
        use_btrfs: true,
    })
}

fn run(program: &str, args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
    let status = Command::new(program).args(args).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} failed with {status}").into())
    }
}
