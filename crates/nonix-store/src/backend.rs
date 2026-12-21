use std::process::Command;

use crate::app::PackageInfo;

#[derive(Debug)]
pub struct PackageBackend;

impl PackageBackend {
    pub fn new() -> Self {
        Self
    }

    fn has_paru() -> bool {
        Command::new("paru").arg("--version").output().is_ok()
    }

    fn pkg_manager() -> &'static str {
        if Self::has_paru() { "paru" } else { "pacman" }
    }

    pub async fn search(&self, query: &str) -> Result<Vec<PackageInfo>, String> {
        let output = tokio::process::Command::new(Self::pkg_manager())
            .args(["-Ss", query])
            .output()
            .await
            .map_err(|e| e.to_string())?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parse_search_output(&stdout))
    }

    pub async fn list_installed(&self) -> Result<Vec<PackageInfo>, String> {
        let output = tokio::process::Command::new("pacman")
            .args(["-Qe"])
            .output()
            .await
            .map_err(|e| e.to_string())?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                let name = parts.next()?.to_string();
                let version = parts.next().unwrap_or("").to_string();
                Some(PackageInfo {
                    name,
                    version,
                    description: String::new(),
                    installed: true,
                    repo: "local".into(),
                })
            })
            .collect())
    }

    pub async fn check_updates(&self) -> Result<Vec<PackageInfo>, String> {
        let output = tokio::process::Command::new("checkupdates")
            .output()
            .await
            .map_err(|e| e.to_string())?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                let name = parts.next()?.to_string();
                let _old = parts.next();
                let _arrow = parts.next();
                let version = parts.next().unwrap_or("").to_string();
                Some(PackageInfo {
                    name,
                    version,
                    description: "Update available".into(),
                    installed: true,
                    repo: "update".into(),
                })
            })
            .collect())
    }

    pub async fn install(&self, name: &str) -> Result<(), String> {
        let status = tokio::process::Command::new(Self::pkg_manager())
            .args(["-S", "--noconfirm", name])
            .status()
            .await
            .map_err(|e| e.to_string())?;

        if status.success() {
            Ok(())
        } else {
            Err(format!("{} install failed with code {}", Self::pkg_manager(), status))
        }
    }

    pub async fn remove(&self, name: &str) -> Result<(), String> {
        let status = tokio::process::Command::new("pacman")
            .args(["-Rns", "--noconfirm", name])
            .status()
            .await
            .map_err(|e| e.to_string())?;

        if status.success() {
            Ok(())
        } else {
            Err(format!("pacman remove failed with code {status}"))
        }
    }
}

fn parse_search_output(output: &str) -> Vec<PackageInfo> {
    let mut packages = Vec::new();
    let mut lines = output.lines().peekable();

    while let Some(header) = lines.next() {
        // Format: repo/name version [installed]
        let description = lines.next().unwrap_or("").trim().to_string();

        let parts: Vec<&str> = header.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }

        let (repo, name) = match parts[0].split_once('/') {
            Some((r, n)) => (r.to_string(), n.to_string()),
            None => ("unknown".to_string(), parts[0].to_string()),
        };

        let version = parts.get(1).unwrap_or(&"").to_string();
        let installed = header.contains("[installed]");

        packages.push(PackageInfo {
            name,
            version,
            description,
            installed,
            repo,
        });
    }

    packages
}
