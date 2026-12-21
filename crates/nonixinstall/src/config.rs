use crate::partition::DiskConfig;

#[derive(Debug)]
pub struct InstallConfig {
    pub keymap: String,
    pub hostname: String,
    pub username: String,
    pub password: String,
    pub encrypt: bool,
    pub luks_password: String,
    pub disk: DiskConfig,
    pub packages: Vec<String>,
}

impl InstallConfig {
    pub fn new() -> Self {
        Self {
            keymap: "us".into(),
            hostname: "nonix".into(),
            username: String::new(),
            password: String::new(),
            encrypt: false,
            luks_password: String::new(),
            disk: DiskConfig::default(),
            packages: Vec::new(),
        }
    }

    pub fn base_packages(&self) -> Vec<&str> {
        vec![
            "base",
            "base-devel",
            "linux-zen",
            "linux-zen-headers",
            "linux-firmware",
            "dinit",
            "elogind-dinit",
            "grub",
            "efibootmgr",
            "networkmanager",
            "networkmanager-dinit",
            "bluez",
            "bluez-dinit",
            "pipewire",
            "pipewire-pulse",
            "wireplumber",
            "mesa",
            "greetd",
            "greetd-tuigreet",
            "zsh",
            "zsh-autosuggestions",
            "zsh-syntax-highlighting",
            "zsh-completions",
            "git",
            "nano",
            "dolphin",
            "mpv",
            "grim",
            "slurp",
            "wf-recorder",
            "xdg-desktop-portal",
            "xdg-desktop-portal-wlr",
        ]
    }
}
