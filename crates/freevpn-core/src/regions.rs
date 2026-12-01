//! Which countries can you exit from, and how stable are they?
//!
//! Live data comes from the Tor Project's Onionoo service (the same data as metrics.torproject.org).
//! We count running exit relays per country, how many carry the `Stable` flag (long uptime),
//! and the country's share of total exit capacity (`exit_probability`). Fetch it **through
//! Tor** (pass the local proxy) so the lookup itself reveals nothing.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;

/// Regions featured in the app, in display order. Data for all countries is still available.
pub const FEATURED: &[(&str, &str)] = &[
    ("nl", "Netherlands"),
    ("de", "Germany"),
    ("se", "Sweden"),
    ("at", "Austria"),
    ("fr", "France"),
    ("no", "Norway"),
    ("ro", "Romania"),
    ("ch", "Switzerland"),
    ("dk", "Denmark"),
    ("lu", "Luxembourg"),
    ("bg", "Bulgaria"),
    ("it", "Italy"),
    ("fi", "Finland"),
    ("gb", "United Kingdom"),
    ("ru", "Russia"),
    ("us", "United States"),
    ("sg", "Singapore"),
    ("ae", "United Arab Emirates"),
];

const ONIONOO: &str = "https://onionoo.torproject.org/details?type=relay&running=true&flag=Exit&fields=country,country_name,exit_probability,flags";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Region {
    /// Lower-case ISO 3166-1 alpha-2 code, as accepted by `EngineConfig::exit_country`.
    pub code: String,
    pub name: String,
    /// Running exit relays in this country.
    pub exits: u32,
    /// Exits with the Stable flag (long, reliable uptime).
    pub stable_exits: u32,
    /// Percentage of all Tor exit capacity in this country.
    pub exit_share: f64,
    /// Our rating: "excellent", "good", "limited", or "unavailable".
    pub rating: &'static str,
}

#[derive(Deserialize)]
struct Details {
    relays: Vec<Relay>,
}

#[derive(Deserialize)]
struct Relay {
    country: Option<String>,
    country_name: Option<String>,
    #[serde(default)]
    exit_probability: f64,
    #[serde(default)]
    flags: Vec<String>,
}

fn rate(stable: u32, share: f64) -> &'static str {
    match (stable, share) {
        (0, _) => "unavailable",
        (s, p) if s >= 20 && p >= 1.0 => "excellent",
        (s, p) if s >= 5 && p >= 0.1 => "good",
        _ => "limited",
    }
}

/// Fetch and rank exit regions. `via_proxy`: our local SOCKS proxy, so the request goes over Tor.
pub async fn fetch(via_proxy: Option<SocketAddr>) -> Result<Vec<Region>> {
    crate::init_crypto();
    let mut builder = reqwest::Client::builder()
        .user_agent("Ondu")
        .timeout(std::time::Duration::from_secs(60));
    if let Some(addr) = via_proxy {
        let proxy = reqwest::Proxy::all(format!("socks5h://{addr}")).map_err(|e| Error::Other(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    let client = builder.build().map_err(|e| Error::Other(e.to_string()))?;
    let details: Details = client
        .get(ONIONOO)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| Error::Other(format!("could not reach Onionoo: {e}")))?
        .json()
        .await
        .map_err(|e| Error::Other(format!("bad Onionoo response: {e}")))?;
    Ok(rank(details.relays))
}

fn rank(relays: Vec<Relay>) -> Vec<Region> {
    let mut by_cc: HashMap<String, Region> = HashMap::new();
    for r in relays {
        let Some(cc) = r.country.map(|c| c.to_ascii_lowercase()) else {
            continue;
        };
        let e = by_cc.entry(cc.clone()).or_insert_with(|| Region {
            name: r.country_name.clone().unwrap_or_else(|| cc.to_uppercase()),
            code: cc,
            exits: 0,
            stable_exits: 0,
            exit_share: 0.0,
            rating: "",
        });
        e.exits += 1;
        if r.flags.iter().any(|f| f == "Stable") {
            e.stable_exits += 1;
        }
        e.exit_share += r.exit_probability * 100.0;
    }
    // Featured countries with zero exits are still listed, so users see why they can't pick them.
    for (cc, name) in FEATURED {
        by_cc.entry(cc.to_string()).or_insert_with(|| Region {
            code: cc.to_string(),
            name: name.to_string(),
            exits: 0,
            stable_exits: 0,
            exit_share: 0.0,
            rating: "",
        });
    }
    let mut out: Vec<Region> = by_cc
        .into_values()
        .map(|mut r| {
            r.rating = rate(r.stable_exits, r.exit_share);
            r
        })
        .collect();
    out.sort_by(|a, b| b.exit_share.total_cmp(&a.exit_share));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relay(cc: &str, p: f64, stable: bool) -> Relay {
        Relay {
            country: Some(cc.into()),
            country_name: None,
            exit_probability: p,
            flags: if stable {
                vec!["Exit".into(), "Stable".into()]
            } else {
                vec!["Exit".into()]
            },
        }
    }

    #[test]
    fn ranks_and_rates() {
        let mut relays: Vec<Relay> = (0..25).map(|_| relay("de", 0.01, true)).collect();
        relays.push(relay("sg", 0.0005, false));
        let out = rank(relays);
        assert_eq!(out[0].code, "de");
        assert_eq!(out[0].exits, 25);
        assert_eq!(out[0].rating, "excellent");
        let sg = out.iter().find(|r| r.code == "sg").unwrap();
        assert_eq!(sg.rating, "unavailable"); // no Stable exits
        let ae = out.iter().find(|r| r.code == "ae").unwrap();
        assert_eq!(ae.exits, 0);
    }
}
