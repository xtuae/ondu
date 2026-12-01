use crate::proxy::{self, SharedClient, Tor};
use crate::routes::RouteConfig;
use crate::stats::{Counters, TrafficStats};
use crate::{Error, Result};
use arti_client::config::TorClientConfigBuilder;
use arti_client::{StreamPrefs, TorClient};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, watch};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Default local proxy port (same as Tor Browser's SOCKS port, which many apps expect).
pub const DEFAULT_PROXY_PORT: u16 = 9150;

/// Static configuration for an [`Engine`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineConfig {
    /// Where Arti keeps its state (guards, keys) and directory cache.
    pub data_dir: PathBuf,
    /// Address for the local SOCKS5/HTTP proxy. Keep this on loopback.
    pub proxy_addr: SocketAddr,
    /// How to reach the Tor network (direct, Snowflake, WebTunnel, obfs4, custom bridges).
    #[serde(default)]
    pub route: RouteConfig,
    /// Two-letter country code for the exit relay (e.g. "de"). `None` = any (fastest).
    #[serde(default)]
    pub exit_country: Option<String>,
}

impl EngineConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            proxy_addr: SocketAddr::from(([127, 0, 0, 1], DEFAULT_PROXY_PORT)),
            route: RouteConfig::default(),
            exit_country: None,
        }
    }
}

/// Connection state, published to UIs through [`Engine::subscribe`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Disconnected,
    #[serde(rename_all = "camelCase")]
    Connecting {
        progress: f32,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    Connected {
        proxy_addr: String,
        tun: bool,
    },
    #[serde(rename_all = "camelCase")]
    Error {
        message: String,
    },
}

struct Running {
    client: Option<SharedClient>,
    proxy_addr: SocketAddr,
    shutdown: CancellationToken,
    tun: Option<CancellationToken>,
}

/// The FreeVPN engine. Cheap to share behind an `Arc`; all methods take `&self`.
pub struct Engine {
    config: RwLock<EngineConfig>,
    status: watch::Sender<Status>,
    running: Mutex<Option<Running>>,
    counters: Arc<Counters>,
}

impl Engine {
    pub fn new(config: EngineConfig) -> Arc<Self> {
        crate::init_crypto();
        Arc::new(Self {
            config: RwLock::new(config),
            status: watch::Sender::new(Status::Disconnected),
            running: Mutex::new(None),
            counters: Arc::default(),
        })
    }

    /// Replace the configuration. Takes effect on the next [`Engine::start`].
    pub fn set_config(&self, config: EngineConfig) {
        *self.config.write().expect("config lock poisoned") = config;
    }

    pub fn config(&self) -> EngineConfig {
        self.config.read().expect("config lock poisoned").clone()
    }

    pub fn status(&self) -> Status {
        self.status.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Status> {
        self.status.subscribe()
    }

    pub fn stats(&self) -> TrafficStats {
        self.counters.snapshot()
    }

    /// Bootstraps Tor and starts the local proxy. Resolves once Tor is ready for traffic
    /// (or fails, or is cancelled by [`Engine::stop`]).
    pub async fn start(self: &Arc<Self>) -> Result<()> {
        let config = self.config();
        let shutdown = CancellationToken::new();
        {
            let mut running = self.running.lock().await;
            if running.is_some() {
                return Err(Error::AlreadyRunning);
            }
            *running = Some(Running {
                client: None,
                proxy_addr: config.proxy_addr,
                shutdown: shutdown.clone(),
                tun: None,
            });
        }
        self.counters.reset();
        self.status.send_replace(Status::Connecting {
            progress: 0.0,
            message: "Starting Tor".into(),
        });

        match self.bootstrap(&config, &shutdown).await {
            Ok(()) => Ok(()),
            Err(e) => {
                shutdown.cancel();
                *self.running.lock().await = None;
                if matches!(e, Error::Other(ref m) if m == CANCELLED) {
                    self.status.send_replace(Status::Disconnected);
                } else {
                    warn!("failed to start: {e}");
                    self.status.send_replace(Status::Error { message: e.to_string() });
                }
                Err(e)
            }
        }
    }

    async fn bootstrap(self: &Arc<Self>, config: &EngineConfig, shutdown: &CancellationToken) -> Result<()> {
        // Validate the exit country and bind first, so bad input or a busy port is reported
        // immediately, not after a 30s bootstrap.
        let prefs = stream_prefs(config.exit_country.as_deref())?;
        let listener = TcpListener::bind(config.proxy_addr).await?;
        let proxy_addr = listener.local_addr()?;

        let mut builder =
            TorClientConfigBuilder::from_directories(config.data_dir.join("state"), config.data_dir.join("cache"));
        config.route.apply(&mut builder)?;
        if cfg!(target_os = "android") {
            relax_permissions(&mut builder);
        }
        let tor_config = builder.build()?;
        let client = TorClient::builder().config(tor_config).create_unbootstrapped()?;

        // Forward bootstrap progress to subscribers.
        let mut events = client.bootstrap_events();
        let status = self.status.clone();
        let progress_stop = shutdown.child_token();
        let progress_guard = progress_stop.clone().drop_guard();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = progress_stop.cancelled() => break,
                    ev = events.next() => match ev {
                        Some(ev) => {
                            status.send_if_modified(|s| match s {
                                Status::Connecting { .. } => {
                                    *s = Status::Connecting { progress: ev.as_frac(), message: ev.to_string() };
                                    true
                                }
                                _ => false,
                            });
                        }
                        None => break,
                    },
                }
            }
        });

        tokio::select! {
            _ = shutdown.cancelled() => return Err(Error::Other(CANCELLED.into())),
            res = client.bootstrap() => res?,
        }
        drop(progress_guard);

        if let Some(cc) = exit_code(config.exit_country.as_deref()) {
            // Bootstrapping succeeds even when no exit exists in the chosen country, and then
            // every connection fails silently. Prove one exit works before saying "connected".
            self.status.send_replace(Status::Connecting {
                progress: 1.0,
                message: format!("Checking for an exit in {cc}"),
            });
            let probe = tokio::time::timeout(
                std::time::Duration::from_secs(60),
                client.connect_with_prefs(("check.torproject.org", 443), &prefs),
            );
            let res = tokio::select! {
                _ = shutdown.cancelled() => return Err(Error::Other(CANCELLED.into())),
                r = probe => r,
            };
            let why = match res {
                Ok(Ok(_stream)) => None,
                Ok(Err(e)) => Some(e.to_string()),
                Err(_) => Some("timed out".to_string()),
            };
            if let Some(why) = why {
                return Err(Error::Other(format!(
                    "No working Tor exit in {cc} right now ({why}). Choose another exit location, or Fastest."
                )));
            }
        }
        let shared: SharedClient = Arc::new(RwLock::new(Arc::new(Tor { client, prefs })));
        {
            let mut running = self.running.lock().await;
            match running.as_mut() {
                Some(r) if !r.shutdown.is_cancelled() => {
                    r.client = Some(shared.clone());
                    r.proxy_addr = proxy_addr;
                }
                _ => return Err(Error::Other(CANCELLED.into())),
            }
        }
        tokio::spawn(proxy::serve(listener, shared, self.counters.clone(), shutdown.clone()));

        info!("Tor is ready; proxy listening on {proxy_addr}");
        self.status.send_replace(Status::Connected {
            proxy_addr: proxy_addr.to_string(),
            tun: false,
        });
        Ok(())
    }

    /// Stops Tor, the proxy and any TUN bridge.
    pub async fn stop(&self) {
        if let Some(r) = self.running.lock().await.take() {
            r.shutdown.cancel();
        }
        self.status.send_replace(Status::Disconnected);
    }

    /// Use fresh circuits (a new exit IP) for all new connections.
    pub async fn new_identity(&self) -> Result<()> {
        let running = self.running.lock().await;
        let client = running
            .as_ref()
            .and_then(|r| r.client.as_ref())
            .ok_or(Error::NotRunning)?;
        let mut guard = client.write().expect("client lock poisoned");
        let fresh = Tor {
            client: guard.client.isolated_client(),
            prefs: guard.prefs.clone(),
        };
        *guard = Arc::new(fresh);
        info!("switched to a new Tor identity");
        Ok(())
    }

    /// Route all packets read from a TUN file descriptor through Tor.
    ///
    /// On Android this is the fd from `VpnService.Builder.establish()`. The engine takes
    /// ownership and closes it when the bridge stops. DNS is answered with fake IPs and the
    /// real names are resolved by the Tor exit, so lookups never leak.
    #[cfg(all(unix, feature = "tun"))]
    pub async fn attach_tun_fd(&self, fd: i32, mtu: u16, call_relay: Option<SocketAddr>) -> Result<()> {
        let mut running = self.running.lock().await;
        let r = running.as_mut().ok_or(Error::NotRunning)?;
        if r.client.is_none() {
            return Err(Error::NotRunning);
        }
        if let Some(old) = r.tun.take() {
            old.cancel();
        }
        let token = r.shutdown.child_token();
        r.tun = Some(token.clone());
        let proxy_addr = r.proxy_addr;
        tokio::spawn(crate::tun::run_fd(fd, mtu, proxy_addr, call_relay, token));
        self.status.send_replace(Status::Connected {
            proxy_addr: proxy_addr.to_string(),
            tun: true,
        });
        Ok(())
    }

    /// Open (and close) a TCP connection to `host:port` through Tor, with the current exit
    /// settings. Used to check that a call relay is reachable. Returns how long it took.
    pub async fn probe(&self, host: &str, port: u16) -> Result<std::time::Duration> {
        let client = {
            let running = self.running.lock().await;
            let shared = running.as_ref().and_then(|r| r.client.clone()).ok_or(Error::NotRunning)?;
            let c = shared.read().expect("client lock poisoned").clone();
            c
        };
        let t0 = std::time::Instant::now();
        let stream = tokio::time::timeout(std::time::Duration::from_secs(45), client.connect((host, port)))
            .await
            .map_err(|_| Error::Other(format!("{host}:{port} didn't answer through Tor within 45 s")))??;
        drop(stream);
        Ok(t0.elapsed())
    }

    /// Stop the TUN bridge but keep Tor and the local proxy running.
    pub async fn detach_tun(&self) {
        let mut running = self.running.lock().await;
        if let Some(r) = running.as_mut() {
            if let Some(t) = r.tun.take() {
                t.cancel();
            }
            if r.client.is_some() {
                self.status.send_replace(Status::Connected {
                    proxy_addr: r.proxy_addr.to_string(),
                    tun: false,
                });
            }
        }
    }
}

const CANCELLED: &str = "cancelled";

/// The requested exit country, upper-cased, or `None` for "any".
fn exit_code(exit_country: Option<&str>) -> Option<String> {
    exit_country
        .map(str::trim)
        .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("any"))
        .map(str::to_ascii_uppercase)
}

fn stream_prefs(exit_country: Option<&str>) -> Result<StreamPrefs> {
    let mut prefs = StreamPrefs::new();
    if let Some(cc) = exit_code(exit_country) {
        let code = cc
            .to_ascii_uppercase()
            .parse()
            .map_err(|e| Error::Other(format!("invalid exit country `{cc}`: {e}")))?;
        prefs.exit_country(code);
    }
    Ok(prefs)
}

/// Android app sandboxes already isolate our data directory, and their ownership model
/// confuses Arti's Unix permission checks, so skip them there.
fn relax_permissions(builder: &mut TorClientConfigBuilder) {
    builder.storage().permissions().dangerously_trust_everyone();
}

#[cfg(test)]
mod tests {
    use super::stream_prefs;

    #[test]
    fn exit_country_codes() {
        for cc in ["us", "GB", "sg", "ae", "ru", "any", ""] {
            assert!(stream_prefs(Some(cc)).is_ok(), "{cc}");
        }
        assert!(stream_prefs(Some("zzz")).is_err());
    }
}
