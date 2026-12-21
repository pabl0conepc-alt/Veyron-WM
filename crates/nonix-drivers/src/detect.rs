use std::process::Command;

#[derive(Debug, Clone)]
pub struct HardwareDevice {
    pub category: DeviceCategory,
    pub name: String,
    pub pci_id: String,
    pub driver: String,
    pub install_command: Option<String>,
    pub installed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceCategory {
    Gpu,
    Wifi,
    Bluetooth,
    Audio,
}

impl std::fmt::Display for DeviceCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gpu => write!(f, "GPU"),
            Self::Wifi => write!(f, "Wi-Fi"),
            Self::Bluetooth => write!(f, "Bluetooth"),
            Self::Audio => write!(f, "Audio"),
        }
    }
}

pub async fn scan_hardware() -> Result<Vec<HardwareDevice>, String> {
    let output = tokio::process::Command::new("lspci")
        .args(["-nn", "-k"])
        .output()
        .await
        .map_err(|e| format!("lspci: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut devices = Vec::new();

    for line in stdout.lines() {
        let lower = line.to_lowercase();

        if lower.contains("vga") || lower.contains("3d controller") || lower.contains("display") {
            let dev = classify_gpu(line);
            devices.push(dev);
        } else if lower.contains("network controller") || lower.contains("wireless") {
            devices.push(HardwareDevice {
                category: DeviceCategory::Wifi,
                name: line.trim().to_string(),
                pci_id: extract_pci_id(line),
                driver: "kernel".into(),
                install_command: None,
                installed: true,
            });
        } else if lower.contains("bluetooth") {
            devices.push(HardwareDevice {
                category: DeviceCategory::Bluetooth,
                name: line.trim().to_string(),
                pci_id: extract_pci_id(line),
                driver: "bluez".into(),
                install_command: Some("sudo pacman -S --noconfirm bluez bluez-utils".into()),
                installed: is_package_installed("bluez"),
            });
        }
    }

    Ok(devices)
}

fn classify_gpu(line: &str) -> HardwareDevice {
    let lower = line.to_lowercase();
    let name = line.trim().to_string();
    let pci_id = extract_pci_id(line);

    if lower.contains("nvidia") {
        HardwareDevice {
            category: DeviceCategory::Gpu,
            name,
            pci_id,
            driver: "nvidia".into(),
            install_command: Some(
                "sudo pacman -S --noconfirm nvidia nvidia-utils nvidia-settings".into(),
            ),
            installed: is_package_installed("nvidia"),
        }
    } else if lower.contains("amd") || lower.contains("radeon") {
        HardwareDevice {
            category: DeviceCategory::Gpu,
            name,
            pci_id,
            driver: "mesa (RADV)".into(),
            install_command: Some(
                "sudo pacman -S --noconfirm mesa vulkan-radeon lib32-mesa lib32-vulkan-radeon".into(),
            ),
            installed: is_package_installed("vulkan-radeon"),
        }
    } else if lower.contains("intel") {
        HardwareDevice {
            category: DeviceCategory::Gpu,
            name,
            pci_id,
            driver: "mesa (ANV)".into(),
            install_command: Some(
                "sudo pacman -S --noconfirm mesa vulkan-intel lib32-mesa".into(),
            ),
            installed: is_package_installed("vulkan-intel"),
        }
    } else {
        HardwareDevice {
            category: DeviceCategory::Gpu,
            name,
            pci_id,
            driver: "unknown".into(),
            install_command: None,
            installed: false,
        }
    }
}

fn extract_pci_id(line: &str) -> String {
    if let Some(start) = line.find('[') {
        if let Some(end) = line[start..].find(']') {
            return line[start + 1..start + end].to_string();
        }
    }
    String::new()
}

fn is_package_installed(pkg: &str) -> bool {
    Command::new("pacman")
        .args(["-Qi", pkg])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}
