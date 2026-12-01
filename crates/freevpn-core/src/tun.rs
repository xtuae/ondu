//! TUN → Tor bridge built on `tun2proxy`.
//!
//! Packets from the TUN device are turned back into TCP streams by a userspace network
//! stack and sent to our local SOCKS5 proxy. DNS uses "virtual" (fake-IP) mode: every
//! name gets an address from 198.18.0.0/15 and the original name is handed to Tor, which
//! resolves it at the exit.
//!
//! Tor only carries TCP. Without a call relay, UDP other than DNS is dropped. With one
//! (`udpgw`), each UDP flow (voice and video calls) is wrapped in a TCP connection that goes
//! through Tor to the relay, which sends it on as real UDP. The local network only ever
//! sees Tor, so this also works where calls themselves are blocked.

use std::net::SocketAddr;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use tun2proxy::{ArgDns, Args, ProxyParameters};

#[cfg(unix)]
pub(crate) async fn run_fd(
    fd: i32,
    mtu: u16,
    proxy_addr: SocketAddr,
    call_relay: Option<SocketAddr>,
    token: CancellationToken,
) {
    let proxy = match ProxyParameters::try_from(format!("socks5://{proxy_addr}").as_str()) {
        Ok(p) => p,
        Err(e) => {
            warn!("invalid proxy address {proxy_addr}: {e}");
            return;
        }
    };
    let mut args = Args::default();
    args.proxy(proxy)
        .dns(ArgDns::Virtual)
        .tun_fd(Some(fd))
        .close_fd_on_drop(true)
        .ipv6_enabled(true)
        .setup(false);
    if let Some(relay) = call_relay {
        info!("call relay enabled: UDP goes through Tor to {relay}");
        args.udpgw_server(relay);
    }

    info!("TUN bridge started (fd {fd}, mtu {mtu})");
    match tun2proxy::general_run_async(args, mtu, false, token).await {
        Ok(sessions) => info!("TUN bridge stopped ({sessions} sessions)"),
        Err(e) => warn!("TUN bridge failed: {e}"),
    }
}
