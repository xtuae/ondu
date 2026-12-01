//! "What's my IP": the address websites see. Uses the Tor Project's own check service, and its
//! relay list for the exit's country, so no third-party IP lookup service is involved. When a
//! local proxy address is given, both requests go through Tor.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

const CHECK: &str = "https://check.torproject.org/api/ip";
const ONIONOO: &str = "https://onionoo.torproject.org/details?fields=country,country_name&search=";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IpInfo {
    /// The address websites see.
    pub ip: String,
    /// True when that address is a Tor exit relay.
    pub is_tor: bool,
    /// Two-letter country code of the exit (Tor's GeoIP), when known.
    pub country_code: Option<String>,
    pub country: Option<String>,
}

#[derive(Deserialize)]
struct Check {
    #[serde(rename = "IsTor")]
    is_tor: bool,
    #[serde(rename = "IP")]
    ip: String,
}

#[derive(Deserialize)]
struct Details {
    relays: Vec<Relay>,
}

#[derive(Deserialize)]
struct Relay {
    country: Option<String>,
    country_name: Option<String>,
}

pub async fn lookup(via_proxy: Option<SocketAddr>) -> Result<IpInfo> {
    crate::init_crypto();
    let mut builder = reqwest::Client::builder()
        .user_agent("Ondu")
        .timeout(std::time::Duration::from_secs(45));
    if let Some(addr) = via_proxy {
        let proxy = reqwest::Proxy::all(format!("socks5h://{addr}")).map_err(|e| Error::Other(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    let client = builder.build().map_err(|e| Error::Other(e.to_string()))?;
    let check: Check = client
        .get(CHECK)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| Error::Other(format!("couldn't check your IP: {e}")))?
        .json()
        .await
        .map_err(|e| Error::Other(format!("unexpected reply: {e}")))?;

    // The exit's country, from the Tor Project's relay list (only meaningful for Tor exits).
    let (mut country_code, mut country) = (None, None);
    if check.is_tor {
        if let Ok(resp) = client.get(format!("{ONIONOO}{}", check.ip)).send().await {
            if let Ok(d) = resp.json::<Details>().await {
                if let Some(r) = d.relays.into_iter().find(|r| r.country.is_some()) {
                    country_code = r.country;
                    country = r.country_name;
                }
            }
        }
    }
    Ok(IpInfo { ip: check.ip, is_tor: check.is_tor, country_code, country })
}

#[cfg(test)]
mod tests {
    /// Network test: `ONDU_TEST_PROXY=127.0.0.1:9150 cargo test -p freevpn-core ip -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn lookup_live() {
        let direct = super::lookup(None).await.unwrap();
        println!("direct: {direct:?}");
        assert!(!direct.is_tor);
        if let Ok(p) = std::env::var("ONDU_TEST_PROXY") {
            let tor = super::lookup(Some(p.parse().unwrap())).await.unwrap();
            println!("via Tor: {tor:?}");
            assert!(tor.is_tor);
            assert!(tor.country.is_some(), "exit country should be known");
        }
    }
}
