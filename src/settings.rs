//! Persistent per-user settings directory (`tems-player`).
//!
//! The directory location follows each platform's convention:
//! - Linux/BSD: `$XDG_CONFIG_HOME/tems-player` or `~/.config/tems-player`
//! - macOS: `~/Library/Application Support/tems-player`
//! - Windows: `%APPDATA%\tems-player`

use anyhow::{bail, Context, Result};
use std::fs;
use std::path::PathBuf;

const APP_DIR_NAME: &str = "tems-player";

/// Returns the settings directory for TeMS Player, creating it if needed.
pub fn settings_dir() -> Result<PathBuf> {
    let dir = settings_dir_path()?;
    create_private_dir(&dir)?;
    Ok(dir)
}

/// Returns the settings directory path without creating it.
pub fn settings_dir_path() -> Result<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|profile| PathBuf::from(profile).join("AppData").join("Roaming"))
            })
            .context("Cannot determine the Windows application data directory (APPDATA)")?;
        Ok(base.join(APP_DIR_NAME))
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .context("Cannot determine the home directory (HOME)")?;
        Ok(home
            .join("Library")
            .join("Application Support")
            .join(APP_DIR_NAME))
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            let xdg = PathBuf::from(xdg);
            if !xdg.as_os_str().is_empty() {
                return Ok(xdg.join(APP_DIR_NAME));
            }
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .context("Cannot determine the home directory (HOME)")?;
        Ok(home.join(".config").join(APP_DIR_NAME))
    }
}

fn create_private_dir(dir: &PathBuf) -> Result<()> {
    if dir.as_os_str().is_empty() {
        bail!("Invalid settings directory");
    }
    fs::create_dir_all(dir)
        .with_context(|| format!("Could not create settings directory {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_path_ends_with_app_directory() {
        let path = settings_dir_path().unwrap();
        assert_eq!(path.file_name().and_then(|name| name.to_str()), Some(APP_DIR_NAME));
    }
}
