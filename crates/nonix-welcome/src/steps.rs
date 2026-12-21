pub struct Step {
    pub title: &'static str,
    pub description: &'static str,
    pub options: Vec<StepOption>,
}

pub struct StepOption {
    pub label: &'static str,
    pub description: &'static str,
    pub command: Option<&'static str>,
}

pub fn all_steps() -> Vec<Step> {
    vec![
        Step {
            title: "Welcome to Nonix",
            description: "Let's set up your system. Press Enter to continue, Esc to skip.",
            options: vec![],
        },
        Step {
            title: "GPU Drivers",
            description: "Select your GPU driver. Press the number to toggle, Enter to apply.",
            options: vec![
                StepOption {
                    label: "NVIDIA (proprietary)",
                    description: "Best performance for NVIDIA GPUs",
                    command: Some("sudo pacman -S --noconfirm nvidia nvidia-utils nvidia-settings"),
                },
                StepOption {
                    label: "NVIDIA (open kernel)",
                    description: "Open-source NVIDIA kernel modules (Turing+)",
                    command: Some("sudo pacman -S --noconfirm nvidia-open nvidia-utils nvidia-settings"),
                },
                StepOption {
                    label: "AMD (mesa)",
                    description: "Open-source driver for AMD GPUs",
                    command: Some("sudo pacman -S --noconfirm mesa vulkan-radeon lib32-mesa lib32-vulkan-radeon"),
                },
                StepOption {
                    label: "Intel (mesa)",
                    description: "Open-source driver for Intel integrated graphics",
                    command: Some("sudo pacman -S --noconfirm mesa vulkan-intel lib32-mesa"),
                },
            ],
        },
        Step {
            title: "Shell",
            description: "Your default shell. Nonix uses zsh with fish-like completions.",
            options: vec![
                StepOption {
                    label: "zsh + completions (recommended)",
                    description: "zsh with autosuggestions and syntax highlighting",
                    command: Some("sudo pacman -S --noconfirm zsh zsh-autosuggestions zsh-syntax-highlighting zsh-completions && chsh -s /bin/zsh"),
                },
                StepOption {
                    label: "bash",
                    description: "Keep the default bash shell",
                    command: None,
                },
            ],
        },
        Step {
            title: "Browser",
            description: "Select a web browser.",
            options: vec![
                StepOption {
                    label: "Firefox",
                    description: "Privacy-focused, open-source",
                    command: Some("sudo pacman -S --noconfirm firefox"),
                },
                StepOption {
                    label: "Chromium",
                    description: "Open-source Chrome base",
                    command: Some("sudo pacman -S --noconfirm chromium"),
                },
                StepOption {
                    label: "Brave",
                    description: "Privacy browser with ad blocking",
                    command: Some("paru -S --noconfirm brave-bin"),
                },
            ],
        },
        Step {
            title: "Terminal",
            description: "Select a terminal emulator.",
            options: vec![
                StepOption {
                    label: "Kitty (recommended)",
                    description: "GPU-accelerated, feature-rich",
                    command: Some("sudo pacman -S --noconfirm kitty"),
                },
                StepOption {
                    label: "Alacritty",
                    description: "Fast, minimal, GPU-accelerated",
                    command: Some("sudo pacman -S --noconfirm alacritty"),
                },
                StepOption {
                    label: "Foot",
                    description: "Lightweight Wayland-native terminal",
                    command: Some("sudo pacman -S --noconfirm foot"),
                },
            ],
        },
        Step {
            title: "Gaming",
            description: "Gaming tools and libraries.",
            options: vec![
                StepOption {
                    label: "Steam",
                    description: "Steam client with Proton support",
                    command: Some("sudo pacman -S --noconfirm steam"),
                },
                StepOption {
                    label: "Lutris",
                    description: "Open-source game manager",
                    command: Some("sudo pacman -S --noconfirm lutris"),
                },
                StepOption {
                    label: "GameMode",
                    description: "Feral Interactive's performance optimizer",
                    command: Some("sudo pacman -S --noconfirm gamemode lib32-gamemode"),
                },
                StepOption {
                    label: "MangoHud",
                    description: "Vulkan/OpenGL overlay for monitoring FPS, temps, CPU/GPU usage",
                    command: Some("sudo pacman -S --noconfirm mangohud lib32-mangohud"),
                },
            ],
        },
        Step {
            title: "Setup Complete",
            description: "Nonix is ready. Press Enter to close and start using your system.",
            options: vec![],
        },
    ]
}
