use std::process::Command;

use crate::config::InstallConfig;

pub async fn run_install(config: &InstallConfig) -> Result<(), Box<dyn std::error::Error>> {
    let root = &config.disk.root_part;
    let efi = &config.disk.efi_part;
    let mountpoint = "/mnt";

    // Mount
    if config.encrypt {
        eprintln!("Setting up LUKS encryption...");
        run("sh", &["-c", &format!(
            "echo '{}' | cryptsetup luksFormat --batch-mode {root}",
            config.luks_password
        )])?;
        run("sh", &["-c", &format!(
            "echo '{}' | cryptsetup open {root} cryptroot",
            config.luks_password
        )])?;

        if config.disk.use_btrfs {
            run("mkfs.btrfs", &["-f", "/dev/mapper/cryptroot"])?;
            mount_btrfs("/dev/mapper/cryptroot", mountpoint)?;
        } else {
            run("mkfs.ext4", &["-F", "/dev/mapper/cryptroot"])?;
            run("mount", &["/dev/mapper/cryptroot", mountpoint])?;
        }
    } else if config.disk.use_btrfs {
        mount_btrfs(root, mountpoint)?;
    } else {
        run("mount", &[root, mountpoint])?;
    }

    // EFI
    run("mkdir", &["-p", &format!("{mountpoint}/boot/efi")])?;
    run("mount", &[efi, &format!("{mountpoint}/boot/efi")])?;

    // Base install via basestrap (Artix)
    eprintln!("Installing base system...");
    let mut base_pkgs = config.base_packages().iter().map(|s| s.to_string()).collect::<Vec<_>>();
    base_pkgs.extend(config.packages.iter().cloned());
    let pkg_str = base_pkgs.join(" ");

    run("sh", &["-c", &format!("basestrap {mountpoint} {pkg_str}")])?;

    // fstab
    eprintln!("Generating fstab...");
    run("sh", &["-c", &format!("fstabgen -U {mountpoint} >> {mountpoint}/etc/fstab")])?;

    // Chroot configuration
    eprintln!("Configuring system...");
    let chroot_script = format!(
        r#"#!/bin/bash
set -e

# Timezone
ln -sf /usr/share/zoneinfo/UTC /etc/localtime
hwclock --systohc

# Locale
echo "en_US.UTF-8 UTF-8" > /etc/locale.gen
locale-gen
echo "LANG=en_US.UTF-8" > /etc/locale.conf

# Keymap
echo "KEYMAP={keymap}" > /etc/vconsole.conf

# Hostname
echo "{hostname}" > /etc/hostname
cat > /etc/hosts << HOSTS
127.0.0.1   localhost
::1         localhost
127.0.1.1   {hostname}.localdomain {hostname}
HOSTS

# User
useradd -m -G wheel -s /bin/zsh {username}
echo "{username}:{password}" | chpasswd
echo "root:{password}" | chpasswd

# Sudoers
sed -i 's/# %wheel ALL=(ALL:ALL) ALL/%wheel ALL=(ALL:ALL) ALL/' /etc/sudoers

# Greetd
mkdir -p /etc/greetd
cat > /etc/greetd/config.toml << GREETD
[terminal]
vt = 1

[default_session]
command = "tuigreet --cmd veryon"
user = "greeter"
GREETD
dinitctl enable greetd 2>/dev/null || true

# Services
dinitctl enable NetworkManager 2>/dev/null || true
dinitctl enable bluetoothd 2>/dev/null || true

# Bootloader
grub-install --target=x86_64-efi --efi-directory=/boot/efi --bootloader-id=NONIX
grub-mkconfig -o /boot/grub/grub.cfg
"#,
        keymap = config.keymap,
        hostname = config.hostname,
        username = config.username,
        password = config.password,
    );

    std::fs::write(format!("{mountpoint}/tmp/nonix-setup.sh"), &chroot_script)?;
    run("sh", &["-c", &format!("artix-chroot {mountpoint} bash /tmp/nonix-setup.sh")])?;

    // Cleanup
    let _ = std::fs::remove_file(format!("{mountpoint}/tmp/nonix-setup.sh"));

    eprintln!("Unmounting...");
    run("umount", &["-R", mountpoint])?;

    Ok(())
}

fn mount_btrfs(device: &str, mountpoint: &str) -> Result<(), Box<dyn std::error::Error>> {
    run("mount", &[device, mountpoint])?;

    // Create subvolumes
    run("btrfs", &["subvolume", "create", &format!("{mountpoint}/@")])?;
    run("btrfs", &["subvolume", "create", &format!("{mountpoint}/@home")])?;
    run("btrfs", &["subvolume", "create", &format!("{mountpoint}/@snapshots")])?;

    run("umount", &[mountpoint])?;

    // Remount with subvolumes
    let opts = "compress=zstd,noatime";
    run("mount", &["-o", &format!("subvol=@,{opts}"), device, mountpoint])?;
    run("mkdir", &["-p", &format!("{mountpoint}/home")])?;
    run("mount", &["-o", &format!("subvol=@home,{opts}"), device, &format!("{mountpoint}/home")])?;
    run("mkdir", &["-p", &format!("{mountpoint}/.nonix-snapshots")])?;
    run("mount", &["-o", &format!("subvol=@snapshots,{opts}"), device, &format!("{mountpoint}/.nonix-snapshots")])?;

    Ok(())
}

fn run(program: &str, args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
    let status = Command::new(program).args(args).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} failed with {status}").into())
    }
}
