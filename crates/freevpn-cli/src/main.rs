//! `freevpn` — run FreeVPN without a GUI.
//!
//! ```text
//! freevpn                         # direct Tor, proxy on 127.0.0.1:9150
//! freevpn --route snowflake       # get around Tor blocking
//! freevpn --system-proxy          # also set the OS proxy while running
//! freevpn --exit-country us       # appear to browse from the United States
//! freevpn regions                 # rank exit countries by live capacity and stability
//! ```

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use freevpn_core::{Engine, EngineConfig, Route, Status, sysproxy};
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum RouteArg {
    Direct,
    Snowflake,
    Webtunnel,
    Obfs4,
    Custom,
}

impl From<RouteArg> for Route {
    fn from(r: RouteArg) -> Self {
        match r {
            RouteArg::Direct => Route::Direct,
            RouteArg::Snowflake => Route::Snowflake,
            RouteArg::Webtunnel => Route::WebTunnel,
            RouteArg::Obfs4 => Route::Obfs4,
            RouteArg::Custom => Route::Custom,
        }
    }
}

#[derive(Debug, Parser)]
#[command(version, about = "Free VPN over the Tor network")]
struct Cli {
    /// Local SOCKS5 + HTTP proxy address.
    #[arg(long, default_value = "127.0.0.1:9150")]
    listen: SocketAddr,
    /// How to reach Tor.
    #[arg(long, value_enum, default_value = "direct")]
    route: RouteArg,
    /// A bridge line (repeatable). Get free bridges at https://bridges.torproject.org
    #[arg(long = "bridge", value_name = "LINE")]
    bridges: Vec<String>,
    /// Path to the lyrebird pluggable-transport binary (default: `lyrebird` on PATH).
    #[arg(long)]
    pt_binary: Option<PathBuf>,
    /// Point the OS proxy settings at FreeVPN while it runs.
    #[arg(long)]
    system_proxy: bool,
    /// Data directory for Tor state and cache.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Exit country, as a two-letter code: us, gb, sg, ae, ru, de, ... (default: any, fastest).
    #[arg(long, value_name = "CC")]
    exit_country: Option<String>,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// List exit countries ranked by live Tor exit capacity and stability.
    Regions {
        /// Fetch through Tor (connects first). Default: direct HTTPS to onionoo.torproject.org.
        #[arg(long)]
        via_tor: bool,
        /// Show every country, not just the top 25 plus the featured ones.
        #[arg(long)]
        all: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,arti_client=warn,tor_=warn".into()),
        )
        .init();
    let cli = Cli::parse();

    let data_dir = match cli.data_dir {
        Some(d) => d,
        None => directories::ProjectDirs::from("org", "FreeVPN", "FreeVPN")
            .context("no home directory")?
            .data_local_dir()
            .to_path_buf(),
    };
    let mut config = EngineConfig::new(data_dir);
    config.proxy_addr = cli.listen;
    config.route.route = cli.route.into();
    config.route.bridge_lines = cli.bridges;
    config.route.pt_binary = cli.pt_binary;
    config.exit_country = cli.exit_country;

    if let Some(Cmd::Regions { via_tor: false, all }) = cli.command {
        print_regions(freevpn_core::regions::fetch(None).await?, all);
        return Ok(());
    }

    let engine = Engine::new(config);
    let mut status = engine.subscribe();
    let printer = tokio::spawn(async move {
        while status.changed().await.is_ok() {
            if let Status::Connecting { progress, message } = &*status.borrow() {
                eprintln!("[{:>3.0}%] {message}", progress * 100.0);
            }
        }
    });

    tokio::select! {
        res = engine.start() => res?,
        _ = tokio::signal::ctrl_c() => { engine.stop().await; return Ok(()); }
    }
    printer.abort();
    let addr = engine.config().proxy_addr;

    if let Some(Cmd::Regions { all, .. }) = cli.command {
        let regions = freevpn_core::regions::fetch(Some(addr)).await;
        engine.stop().await;
        print_regions(regions?, all);
        return Ok(());
    }
    eprintln!("Connected to Tor. SOCKS5/HTTP proxy on {addr}. Press Ctrl+C to stop.");

    if cli.system_proxy {
        match sysproxy::enable(addr) {
            Ok(()) => eprintln!("System proxy enabled."),
            Err(e) => eprintln!("Could not set system proxy: {e}"),
        }
    }

    tokio::signal::ctrl_c().await?;
    if cli.system_proxy {
        let _ = sysproxy::disable();
    }
    let s = engine.stats();
    engine.stop().await;
    eprintln!(
        "Stopped. {} connections, {} B up, {} B down.",
        s.total_connections, s.bytes_up, s.bytes_down
    );
    Ok(())
}

fn print_regions(regions: Vec<freevpn_core::regions::Region>, all: bool) {
    use freevpn_core::regions::FEATURED;
    println!(
        "{:<4} {:<26} {:>6} {:>7} {:>8}  rating",
        "code", "country", "exits", "stable", "share"
    );
    for (i, r) in regions.iter().enumerate() {
        let featured = FEATURED.iter().any(|(cc, _)| *cc == r.code);
        if all || i < 25 || featured {
            println!(
                "{:<4} {:<26} {:>6} {:>7} {:>7.2}%  {}{}",
                r.code,
                r.name,
                r.exits,
                r.stable_exits,
                r.exit_share,
                r.rating,
                if featured { "  *" } else { "" }
            );
        }
    }
    println!("\n* featured. Use one with: freevpn --exit-country <code>");
}
