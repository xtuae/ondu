use freevpn_core::{DEFAULT_PROXY_PORT, RouteConfig};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// User settings, persisted as JSON in the app config directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub route: RouteConfig,
    pub proxy_port: u16,
    /// Desktop: point the OS proxy at Ondu while connected.
    pub system_proxy: bool,
    /// Two-letter exit country code, or `None` for any (fastest).
    pub exit_country: Option<String>,
    /// Show system notifications (connected, failed, update available).
    pub notifications: bool,
    /// Desktop: start Ondu (hidden, in the menu bar) when you log in.
    pub launch_at_login: bool,
    /// Connect as soon as Ondu starts.
    pub connect_on_launch: bool,
    /// macOS: show the Dock icon. Off = menu bar only.
    pub show_in_dock: bool,
    /// Desktop: check for and offer signed updates automatically.
    pub auto_update: bool,
    /// Android: apps (package names) that skip Tor entirely. Not shown in the UI yet: where
    /// calls are blocked (e.g. the UAE) skipping Tor makes them fail; use `call_relay`.
    pub call_apps: Vec<String>,
    /// Android: send voice and video calls (UDP) through Tor to a call relay. On by default.
    pub calls: bool,
    /// Android: a custom call relay ("IP:port"). `None` uses Ondu's built-in relay.
    pub call_relay: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            route: RouteConfig::default(),
            proxy_port: DEFAULT_PROXY_PORT,
            system_proxy: true,
            exit_country: None,
            notifications: true,
            launch_at_login: false,
            connect_on_launch: false,
            show_in_dock: true,
            auto_update: true,
            call_apps: Vec::new(),
            calls: true,
            call_relay: None,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self)?)
    }
}
