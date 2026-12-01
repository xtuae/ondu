//! Look up the newest Ondu release for a platform on GitHub (used where there's no built-in
//! updater, such as Android). Goes through Tor when a local proxy address is given.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

const RELEASES: &str = "https://api.github.com/repos/xtuae/ondu/releases?per_page=30";

/// A newer release than the running one.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    /// Release page, for the user to open in a browser.
    pub url: String,
    pub notes: Option<String>,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    #[serde(default)]
    draft: bool,
}

fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.split('.').map(|p| p.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u64>().ok());
    Some((it.next()??, it.next().flatten().unwrap_or(0), it.next().flatten().unwrap_or(0)))
}

/// The newest release whose tag is `<tag_prefix><version>` and is newer than `current`, if any.
pub async fn newer_than(current: &str, tag_prefix: &str, via_proxy: Option<SocketAddr>) -> Result<Option<Release>> {
    crate::init_crypto();
    let mut builder = reqwest::Client::builder()
        .user_agent("Ondu")
        .timeout(std::time::Duration::from_secs(45));
    if let Some(addr) = via_proxy {
        let proxy = reqwest::Proxy::all(format!("socks5h://{addr}")).map_err(|e| Error::Other(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    let client = builder.build().map_err(|e| Error::Other(e.to_string()))?;
    let list: Vec<GhRelease> = client
        .get(RELEASES)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| Error::Other(format!("couldn't reach GitHub: {e}")))?
        .json()
        .await
        .map_err(|e| Error::Other(format!("unexpected reply from GitHub: {e}")))?;
    Ok(pick(current, tag_prefix, list))
}

fn pick(current: &str, tag_prefix: &str, list: Vec<GhRelease>) -> Option<Release> {
    let cur = parse(current)?;
    list.into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let v = r.tag_name.strip_prefix(tag_prefix)?.to_string();
            let p = parse(&v)?;
            (p > cur).then_some((p, Release { version: v, url: r.html_url, notes: r.body }))
        })
        .max_by_key(|(p, _)| *p)
        .map(|(_, r)| r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str) -> GhRelease {
        GhRelease { tag_name: tag.into(), html_url: format!("https://x/{tag}"), body: None, draft: false }
    }

    #[test]
    fn picks_newest_matching_platform() {
        let list = vec![rel("macos-v0.9.0"), rel("android-v0.2.1"), rel("android-v0.3.0"), rel("android-v0.2.10")];
        assert_eq!(pick("0.2.1", "android-v", list).unwrap().version, "0.3.0");
        assert!(pick("0.3.0", "android-v", vec![rel("android-v0.3.0"), rel("android-v0.2.9")]).is_none());
        assert_eq!(pick("0.2.9", "android-v", vec![rel("android-v0.2.10")]).unwrap().version, "0.2.10");
    }
}
