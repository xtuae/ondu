//! # freevpn-core
//!
//! The engine behind FreeVPN. It embeds [Arti](https://gitlab.torproject.org/tpo/core/arti),
//! the Tor Project's memory-safe Rust implementation of Tor, and exposes it in three ways:
//!
//! * free **routes** into Tor: direct, or via Snowflake / WebTunnel / obfs4 bridges for
//!   censored networks,
//! * a local **mixed proxy** (SOCKS5 + HTTP CONNECT on one port) that any app can use,
//! * optional **system proxy** configuration on macOS, Windows and Linux (GNOME/KDE),
//! * a **TUN bridge** that routes an entire device (e.g. an Android `VpnService` fd)
//!   through Tor, with fake-IP DNS so names are resolved by Tor exits and never leak.

mod engine;
mod error;
mod proxy;
#[cfg(feature = "regions")]
pub mod regions;
#[cfg(feature = "regions")]
pub mod releases;
#[cfg(feature = "regions")]
pub mod ip;
pub mod routes;
mod stats;
pub mod sysproxy;
#[cfg(feature = "tun")]
mod tun;

pub use engine::{DEFAULT_PROXY_PORT, Engine, EngineConfig, Status};
pub use error::{Error, Result};
pub use routes::{Route, RouteConfig};
pub use stats::TrafficStats;

/// Select rustls' `ring` crypto provider (portable to Android, iOS and Windows ARM).
/// Safe to call repeatedly; a provider installed earlier by the host app is kept.
pub fn init_crypto() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
