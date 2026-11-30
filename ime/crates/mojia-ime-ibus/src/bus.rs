//! Finding the IBus bus address and connecting to it.
//!
//! IBus usually runs its *own* private D-Bus daemon (note `IBUS_ADDRESS` in
//! `~/.config/ibus/bus/*`), so `Connection::session()` is wrong on most
//! desktops. The lookup order mirrors libibus:
//!
//! 1. `$IBUS_ADDRESS` (set by `ibus-daemon` for processes it spawns)
//! 2. `~/.config/ibus/bus/<machine-id>-<display>` files, newest matching one

use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use zbus::Connection;

/// Return the address of the IBus bus, if one can be found.
pub fn find_address() -> Result<String> {
    if let Ok(addr) = std::env::var("IBUS_ADDRESS") {
        if !addr.trim().is_empty() {
            return Ok(addr);
        }
    }

    let config_home = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".config")))
        .context("neither XDG_CONFIG_HOME nor HOME is set")?;
    let bus_dir = config_home.join("ibus").join("bus");

    let display = std::env::var("DISPLAY").unwrap_or_default();
    let wayland = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    let display_tag = if !wayland.is_empty() {
        format!("wayland-{}", wayland.trim_start_matches("wayland-"))
    } else {
        display
            .rsplit(':')
            .next()
            .unwrap_or_default()
            .split('.')
            .next()
            .unwrap_or_default()
            .to_string()
    };

    let entries =
        std::fs::read_dir(&bus_dir).with_context(|| format!("reading {}", bus_dir.display()))?;

    let mut best: Option<(bool, std::time::SystemTime, String)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let contents = std::fs::read_to_string(&path).unwrap_or_default();
        let Some(addr) = contents
            .lines()
            .find_map(|l| l.strip_prefix("IBUS_ADDRESS="))
            .map(str::trim)
            .filter(|a| !a.is_empty())
        else {
            continue;
        };

        // Prefer a bus file that belongs to the current display; fall back to
        // the most recently written one.
        let matches_display = !display_tag.is_empty() && name.ends_with(&display_tag);
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        let better = match &best {
            None => true,
            Some((best_matches, best_mtime, _)) => {
                (matches_display, mtime) > (*best_matches, *best_mtime)
            }
        };
        if better {
            best = Some((matches_display, mtime, addr.to_string()));
        }
    }

    best.map(|(_, _, addr)| addr).ok_or_else(|| {
        anyhow!(
            "no IBus bus address found in {} (is ibus-daemon running?)",
            bus_dir.display()
        )
    })
}

/// Connect to the IBus bus.
pub async fn connect() -> Result<Connection> {
    let address = find_address()?;
    tracing::debug!(%address, "connecting to IBus bus");
    let connection = zbus::connection::Builder::address(address.as_str())?
        .build()
        .await
        .context("connecting to the IBus bus")?;
    Ok(connection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_from_env_wins() {
        // Not parallel-safe with other env-mutating tests; keep it isolated.
        unsafe { std::env::set_var("IBUS_ADDRESS", "unix:path=/tmp/nope") };
        let addr = find_address().unwrap();
        unsafe { std::env::remove_var("IBUS_ADDRESS") };
        assert_eq!(addr, "unix:path=/tmp/nope");
    }
}
