use std::collections::HashSet;

struct SoftwareGroup {
    name: &'static str,
    packages: Vec<(&'static str, &'static str)>,
}

pub async fn select_packages() -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let groups = vec![
        SoftwareGroup {
            name: "Browser",
            packages: vec![
                ("firefox", "Firefox — privacy-focused, open-source"),
                ("chromium", "Chromium — open-source Chrome base"),
                ("brave-bin", "Brave — privacy browser with ad blocking (AUR)"),
            ],
        },
        SoftwareGroup {
            name: "Terminal",
            packages: vec![
                ("kitty", "Kitty — GPU-accelerated, feature-rich"),
                ("alacritty", "Alacritty — fast, minimal, GPU-accelerated"),
                ("foot", "Foot — lightweight Wayland-native terminal"),
            ],
        },
        SoftwareGroup {
            name: "Editor",
            packages: vec![
                ("nano", "nano — simple terminal editor (already included)"),
                ("helix", "Helix — modal editor written in Rust"),
                ("neovim", "Neovim — extensible Vim fork"),
            ],
        },
        SoftwareGroup {
            name: "Office",
            packages: vec![
                ("libreoffice-fresh", "LibreOffice — full office suite"),
                ("onlyoffice-bin", "OnlyOffice — MS Office compatible (AUR)"),
            ],
        },
        SoftwareGroup {
            name: "Gaming",
            packages: vec![
                ("steam", "Steam — game client with Proton"),
                ("lutris", "Lutris — open-source game manager"),
                ("gamemode", "GameMode — performance optimizer"),
                ("mangohud", "MangoHud — FPS/performance overlay"),
            ],
        },
        SoftwareGroup {
            name: "Development",
            packages: vec![
                ("rustup", "Rustup — Rust toolchain manager"),
                ("visual-studio-code-bin", "VS Code (AUR)"),
                ("docker", "Docker — containerization"),
            ],
        },
    ];

    let mut selected = HashSet::new();

    for group in &groups {
        eprintln!("\n=== {} ===", group.name);
        eprintln!("Enter numbers to toggle (space-separated), or press Enter to skip:");
        for (i, (_, desc)) in group.packages.iter().enumerate() {
            eprintln!("  {}. {}", i + 1, desc);
        }

        let input = crate::ui::ask_input("Selection", "").await?;
        for token in input.split_whitespace() {
            if let Ok(n) = token.parse::<usize>() {
                if n > 0 && n <= group.packages.len() {
                    selected.insert(group.packages[n - 1].0.to_string());
                }
            }
        }
    }

    Ok(selected.into_iter().collect())
}
