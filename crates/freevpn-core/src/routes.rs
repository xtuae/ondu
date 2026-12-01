//! Free routes into the Tor network.
//!
//! * [`Route::Direct`]: connect straight to public Tor relays (fastest, but trivially
//!   blocked or noticed on censored networks).
//! * [`Route::Snowflake`]: tunnel through short-lived WebRTC proxies run by volunteers'
//!   browsers, looking like a video call. Works in most censored countries, with no setup.
//! * [`Route::WebTunnel`]: looks like ordinary HTTPS/WebSocket traffic to a website.
//! * [`Route::Obfs4`]: randomized-looking traffic to unlisted bridge relays.
//! * [`Route::Custom`]: any `Bridge ...` lines the user pastes (from bridges.torproject.org,
//!   Telegram @GetBridgesBot, or email to bridges@torproject.org).
//!
//! Every route except `Direct` needs a pluggable-transport binary. We use **lyrebird**, Tor's
//! single PT binary that implements obfs4, meek, WebTunnel and Snowflake. Apps bundle it next
//! to the executable (a Tauri sidecar on desktop, a native lib on Android).

use crate::{Error, Result};
use arti_client::config::pt::TransportConfigBuilder;
use arti_client::config::{BridgeConfigBuilder, CfgPath, TorClientConfigBuilder};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Route {
    #[default]
    Direct,
    Snowflake,
    WebTunnel,
    Obfs4,
    Custom,
}

/// How the engine reaches the Tor network.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RouteConfig {
    pub route: Route,
    /// User-supplied bridge lines. Required for WebTunnel/obfs4/Custom; optional for
    /// Snowflake (the built-in Tor Project bridges are used when empty).
    pub bridge_lines: Vec<String>,
    /// Path to the pluggable-transport binary (lyrebird). `None` means `lyrebird` on PATH.
    pub pt_binary: Option<PathBuf>,
}

/// The Tor Project's public default Snowflake bridges (as shipped in Tor Browser). The
/// addresses are placeholders by design: Snowflake finds real proxies through the broker.
pub const DEFAULT_SNOWFLAKE_BRIDGES: &[&str] = &[
    "snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 fingerprint=2B280B23E1107BB62ABFC40DDCC8824814F80A72 url=https://1098762253.rsc.cdn77.org/ fronts=www.cdn77.com,www.phpmyadmin.net ice=stun:stun.antisip.com:3478,stun:stun.epygi.com:3478,stun:stun.uls.co.za:3478,stun:stun.voipgate.com:3478,stun:stun.mixvoip.com:3478,stun:stun.nextcloud.com:3478,stun:stun.bethesda.net:3478,stun:stun.nextcloud.com:443 utls-imitate=hellorandomizedalpn",
    "snowflake 192.0.2.4:80 8838024498816A039FCBBAB14E6F40A0843051FA fingerprint=8838024498816A039FCBBAB14E6F40A0843051FA url=https://1098762253.rsc.cdn77.org/ fronts=www.cdn77.com,www.phpmyadmin.net ice=stun:stun.antisip.com:3478,stun:stun.epygi.com:3478,stun:stun.uls.co.za:3478,stun:stun.voipgate.com:3478,stun:stun.mixvoip.com:3478,stun:stun.nextcloud.com:3478,stun:stun.bethesda.net:3478,stun:stun.nextcloud.com:443 utls-imitate=hellorandomizedalpn",
];

impl RouteConfig {
    /// Apply this route to an Arti config builder.
    pub(crate) fn apply(&self, builder: &mut TorClientConfigBuilder) -> Result<()> {
        if self.route == Route::Direct {
            return Ok(());
        }
        let mut lines: Vec<String> = self
            .bridge_lines
            .iter()
            .map(|l| normalize(l))
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() && self.route == Route::Snowflake {
            lines = DEFAULT_SNOWFLAKE_BRIDGES.iter().map(|s| s.to_string()).collect();
        }
        if lines.is_empty() {
            return Err(Error::Other(format!(
                "the {:?} route needs bridge lines; get some free at https://bridges.torproject.org",
                self.route
            )));
        }

        let mut protocols = Vec::new();
        for line in &lines {
            let bridge: BridgeConfigBuilder = line
                .parse()
                .map_err(|e| Error::Other(format!("invalid bridge line `{line}`: {e}")))?;
            if let Some(t) = line
                .split_whitespace()
                .next()
                .filter(|t| t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            {
                // A line that starts with an address (no transport) is a plain bridge.
                if t.parse::<std::net::IpAddr>().is_err()
                    && !t.contains(':')
                    && !protocols.iter().any(|p: &String| p == t)
                {
                    protocols.push(t.to_string());
                }
            }
            builder.bridges().bridges().push(bridge);
        }

        if !protocols.is_empty() {
            let path = self.pt_binary.clone().unwrap_or_else(|| PathBuf::from("lyrebird"));
            let mut transport = TransportConfigBuilder::default();
            transport
                .protocols(
                    protocols
                        .iter()
                        .map(|p| p.parse())
                        .collect::<std::result::Result<Vec<_>, _>>()
                        .map_err(|e| Error::Other(format!("invalid transport name: {e}")))?,
                )
                .path(CfgPath::new_literal(path))
                .run_on_startup(false);
            builder.bridges().transports().push(transport);
        }
        Ok(())
    }
}

/// Accept lines with or without the leading `Bridge ` keyword (torrc style).
fn normalize(line: &str) -> String {
    let line = line.trim();
    let line = line
        .strip_prefix("Bridge ")
        .or_else(|| line.strip_prefix("bridge "))
        .unwrap_or(line);
    line.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snowflake_defaults_parse() {
        let mut b = TorClientConfigBuilder::from_directories("/tmp/s", "/tmp/c");
        RouteConfig {
            route: Route::Snowflake,
            ..Default::default()
        }
        .apply(&mut b)
        .unwrap();
        b.build().unwrap();
    }

    #[test]
    fn obfs4_requires_lines() {
        let mut b = TorClientConfigBuilder::from_directories("/tmp/s", "/tmp/c");
        assert!(
            RouteConfig {
                route: Route::Obfs4,
                ..Default::default()
            }
            .apply(&mut b)
            .is_err()
        );
    }

    #[test]
    fn strips_bridge_keyword() {
        assert_eq!(normalize("  Bridge obfs4 1.2.3.4:443 X "), "obfs4 1.2.3.4:443 X");
    }
}
