#[cfg(desktop)]
mod desktop;
mod settings;

use freevpn_core::{Engine, EngineConfig, Status, TrafficStats};
use serde::Serialize;
pub(crate) use settings::Settings;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

pub(crate) struct AppState {
    pub(crate) engine: Arc<Engine>,
    pub(crate) settings: Mutex<Settings>,
    settings_path: PathBuf,
    data_dir: PathBuf,
    /// Whether we changed the OS proxy and must restore it.
    system_proxy_active: Mutex<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    status: Status,
    stats: TrafficStats,
    settings: Settings,
    platform: &'static str,
    /// True where connecting captures all device traffic (Android VpnService).
    full_tunnel: bool,
    /// Desktop: whether we currently have the OS proxy pointed at our port.
    system_proxy_active: bool,
    /// App version, e.g. "0.2.0".
    version: String,
    /// Desktop: an update the background check found, if any.
    update: Option<UpdateInfo>,
    /// Ondu's built-in call relay, shown in Settings → Calls.
    default_call_relay: &'static str,
}

#[cfg(desktop)]
use desktop::UpdateInfo;
#[cfg(not(desktop))]
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    version: String,
    notes: Option<String>,
    /// Release page to download from (no built-in updater on this platform).
    url: Option<String>,
}

/// Passed by the login item so Ondu starts in the menu bar without a window.
#[cfg(desktop)]
const HIDDEN_ARG: &str = "--hidden";

const FULL_TUNNEL: bool = cfg!(target_os = "android");
const TUN_MTU: u16 = 1500;

fn engine_config(state: &AppState, s: &Settings) -> EngineConfig {
    let mut c = EngineConfig::new(&state.data_dir);
    c.proxy_addr = SocketAddr::from(([127, 0, 0, 1], s.proxy_port));
    c.route = s.route.clone();
    c.exit_country = s.exit_country.clone();
    if c.route.pt_binary.is_none() {
        c.route.pt_binary = bundled_lyrebird();
    }
    c
}

/// Locate the lyrebird pluggable-transport binary shipped with the app.
///
/// * Desktop: a Tauri sidecar placed next to the executable.
/// * Android: packaged as `liblyrebird.so` in jniLibs so it lands in the (executable)
///   native library directory, the same directory as our own Rust library.
fn bundled_lyrebird() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
        let lib = maps
            .lines()
            .filter_map(|l| l.split_whitespace().nth(5))
            .find(|p| p.ends_with("/libfreevpn_app_lib.so"))?;
        let candidate = std::path::Path::new(lib).parent()?.join("liblyrebird.so");
        candidate.exists().then_some(candidate)
    }
    #[cfg(not(target_os = "android"))]
    {
        let name = if cfg!(windows) { "lyrebird.exe" } else { "lyrebird" };
        let candidate = std::env::current_exe().ok()?.parent()?.join(name);
        candidate.exists().then_some(candidate)
    }
}

#[tauri::command]
fn snapshot(app: AppHandle, state: State<'_, AppState>) -> Snapshot {
    #[cfg(desktop)]
    let update = app.state::<desktop::Desktop>().available.lock().unwrap().clone();
    #[cfg(not(desktop))]
    let update = None;
    Snapshot {
        version: app.package_info().version.to_string(),
        update,
        default_call_relay: DEFAULT_CALL_RELAY,
        status: state.engine.status(),
        stats: state.engine.stats(),
        settings: state.settings.lock().unwrap().clone(),
        platform: std::env::consts::OS,
        full_tunnel: FULL_TUNNEL,
        system_proxy_active: *state.system_proxy_active.lock().unwrap(),
    }
}

#[tauri::command]
fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<(), String> {
    persist_settings(&app, &state, settings)
}

/// Save settings, apply them to the engine and (on desktop) to the OS.
pub(crate) fn persist_settings(app: &AppHandle, state: &AppState, settings: Settings) -> Result<(), String> {
    let old = state.settings.lock().unwrap().clone();
    #[cfg(desktop)]
    desktop::apply_settings(app, &old, &settings)?;
    #[cfg(not(desktop))]
    let _ = (app, &old);
    settings.save(&state.settings_path).map_err(|e| e.to_string())?;
    state.engine.set_config(engine_config(state, &settings));
    *state.settings.lock().unwrap() = settings;
    Ok(())
}

/// Desktop: check the update feed now.
#[tauri::command]
async fn check_update(app: AppHandle) -> Result<Option<UpdateInfo>, String> {
    #[cfg(desktop)]
    return desktop::check_for_update(&app).await;
    #[cfg(not(desktop))]
    {
        // No built-in updater here: look for a newer release on GitHub (through Tor if connected).
        let via = match app.state::<AppState>().engine.status() {
            Status::Connected { proxy_addr, .. } => proxy_addr.parse().ok(),
            _ => None,
        };
        let current = app.package_info().version.to_string();
        let rel = freevpn_core::releases::newer_than(&current, "android-v", via)
            .await
            .map_err(|e| e.to_string())?;
        Ok(rel.map(|r| UpdateInfo { version: r.version, notes: r.notes, url: Some(r.url) }))
    }
}

/// The address websites see. Connected: looked up through Tor. Disconnected: looked up
/// directly (only when the user asks), so they can see what's exposed without Ondu.
#[tauri::command]
async fn my_ip(state: State<'_, AppState>) -> Result<freevpn_core::ip::IpInfo, String> {
    let via = match state.engine.status() {
        Status::Connected { proxy_addr, .. } => Some(proxy_addr.parse().map_err(|e| format!("{e}"))?),
        _ => None,
    };
    freevpn_core::ip::lookup(via).await.map_err(|e| e.to_string())
}

/// Ondu's own call relay (AWS Lightsail, Mumbai). Used unless the user sets their own.
/// It can see which call servers are reached, never who is calling (traffic arrives via Tor).
pub(crate) const DEFAULT_CALL_RELAY: &str = "13.127.124.247:443";

/// The call relay to use, if calls are on: the user's own valid relay, else the built-in one.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn call_relay_addr(s: &Settings) -> Option<SocketAddr> {
    if !s.calls {
        return None;
    }
    s.call_relay
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .and_then(|r| r.parse().ok())
        .or_else(|| DEFAULT_CALL_RELAY.parse().ok())
}

/// Check that a call relay ("IP:port") answers through Tor. Needs Ondu to be connected.
#[tauri::command]
async fn test_relay(state: State<'_, AppState>, address: String) -> Result<u64, String> {
    let addr: SocketAddr = address
        .trim()
        .parse()
        .map_err(|_| "Enter the relay as IP:port, for example 203.0.113.7:443".to_string())?;
    let took = state
        .engine
        .probe(&addr.ip().to_string(), addr.port())
        .await
        .map_err(|e| match e {
            freevpn_core::Error::NotRunning => "Connect first: the relay is tested through Tor".to_string(),
            e => e.to_string(),
        })?;
    Ok(took.as_millis() as u64)
}

/// Call apps the user can let skip Tor on Android. Tor carries only TCP, so live voice and
/// video (UDP) can't go through it. Keep in sync with <queries> in the vpn plugin's manifest.
const CALL_APPS: &[(&str, &str)] = &[
    ("com.whatsapp", "WhatsApp"),
    ("com.whatsapp.w4b", "WhatsApp Business"),
    ("org.telegram.messenger", "Telegram"),
    ("org.thoughtcrime.securesms", "Signal"),
    ("com.google.android.apps.tachyon", "Google Meet"),
    ("us.zoom.videomeetings", "Zoom"),
    ("com.facebook.orca", "Messenger"),
    ("com.microsoft.teams", "Microsoft Teams"),
    ("com.viber.voip", "Viber"),
    ("com.discord", "Discord"),
    ("im.thebot.messenger", "BOTIM"),
    ("com.imo.android.imoim", "imo"),
    ("jp.naver.line.android", "LINE"),
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CallApp {
    package: &'static str,
    name: &'static str,
}

/// The known call apps installed on this device (Android). Empty elsewhere.
#[tauri::command]
fn call_apps(app: AppHandle) -> Vec<CallApp> {
    #[cfg(target_os = "android")]
    {
        use tauri_plugin_vpn::VpnExt;
        let installed = app
            .vpn()
            .installed(CALL_APPS.iter().map(|(p, _)| p.to_string()).collect())
            .unwrap_or_default();
        CALL_APPS
            .iter()
            .filter(|(p, _)| installed.iter().any(|i| i == p))
            .map(|(package, name)| CallApp { package, name })
            .collect()
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, CALL_APPS);
        Vec::new()
    }
}

/// Open one of Ondu's own links (website, releases, source) or the Tor Project's in the
/// system browser. Anything else is refused.
#[tauri::command]
fn open_link(app: AppHandle, url: String) -> Result<(), String> {
    const ALLOWED: &[&str] = &[
        "https://xtuae.github.io/ondu",
        "https://github.com/xtuae/ondu",
        "https://bridges.torproject.org",
        "https://donate.torproject.org",
        "https://snowflake.torproject.org",
    ];
    if !ALLOWED.iter().any(|p| url == *p || url.starts_with(&format!("{p}/"))) {
        return Err("link not allowed".into());
    }
    use tauri_plugin_opener::OpenerExt;
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Desktop: download, verify and install the update, then restart.
#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> {
    #[cfg(desktop)]
    return desktop::install_update(&app).await;
    #[cfg(not(desktop))]
    {
        let _ = app;
        Err("updates come from the app store on this platform".into())
    }
}

#[tauri::command]
async fn connect(app: AppHandle) -> Result<Option<String>, String> {
    connect_now(&app).await
}

/// Connect with the saved settings (used by the app, the menu bar and connect-on-launch).
pub(crate) async fn connect_now(app: &AppHandle) -> Result<Option<String>, String> {
    let state = app.state::<AppState>();
    let settings = state.settings.lock().unwrap().clone();
    state.engine.set_config(engine_config(&state, &settings));
    state.engine.start().await.map_err(|e| e.to_string())?;

    match after_connect(app, &state, &settings).await {
        Ok(warning) => Ok(warning),
        Err(e) => {
            state.engine.stop().await;
            Err(e)
        }
    }
}

#[cfg(target_os = "android")]
async fn after_connect(app: &AppHandle, state: &AppState, _settings: &Settings) -> Result<Option<String>, String> {
    use tauri_plugin_vpn::{StartRequest, VpnExt};
    if !app.vpn().prepare().map_err(|e| e.to_string())? {
        return Err("VPN permission was denied".into());
    }
    let resp = app
        .vpn()
        .start(StartRequest {
            mtu: TUN_MTU,
            session_name: "Ondu (Tor)".into(),
            bypass_apps: _settings.call_apps.clone(),
        })
        .map_err(|e| e.to_string())?;
    let relay = call_relay_addr(_settings);
    state
        .engine
        .attach_tun_fd(resp.fd, TUN_MTU, relay)
        .await
        .map(|()| None)
        .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "android"))]
async fn after_connect(_app: &AppHandle, state: &AppState, settings: &Settings) -> Result<Option<String>, String> {
    let _ = TUN_MTU;
    if settings.system_proxy {
        let addr = state.engine.config().proxy_addr;
        // networksetup / osascript block (the macOS password prompt waits for the user).
        let res = tokio::task::spawn_blocking(move || freevpn_core::sysproxy::enable(addr))
            .await
            .map_err(|e| e.to_string())?;
        match res {
            Ok(()) => *state.system_proxy_active.lock().unwrap() = true,
            // Not fatal: the local proxy still works for apps configured manually.
            Err(e) => {
                tracing::warn!("could not set system proxy: {e}");
                return Ok(Some(format!(
                    "Connected, but the system proxy wasn't set ({e}). Apps can still use SOCKS5/HTTP at {addr}."
                )));
            }
        }
    }
    Ok(None)
}

pub(crate) async fn shutdown(app: &AppHandle) {
    let state = app.state::<AppState>();
    #[cfg(target_os = "android")]
    {
        use tauri_plugin_vpn::VpnExt;
        state.engine.detach_tun().await;
        let _ = app.vpn().stop();
    }
    if std::mem::take(&mut *state.system_proxy_active.lock().unwrap()) {
        // Blocking: on macOS this may wait for the admin password prompt.
        match tokio::task::spawn_blocking(freevpn_core::sysproxy::disable).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("could not restore system proxy: {e}"),
            Err(e) => tracing::warn!("could not restore system proxy: {e}"),
        }
    }
    state.engine.stop().await;
}

#[tauri::command]
async fn disconnect(app: AppHandle) -> Result<(), String> {
    shutdown(&app).await;
    Ok(())
}

/// Live exit-country ranking, fetched through Tor so the lookup stays private.
#[tauri::command]
async fn regions(state: State<'_, AppState>) -> Result<Vec<freevpn_core::regions::Region>, String> {
    let Status::Connected { proxy_addr, .. } = state.engine.status() else {
        return Err("Connect first: the region list is fetched through Tor".into());
    };
    let addr = proxy_addr.parse().map_err(|e| format!("{e}"))?;
    freevpn_core::regions::fetch(Some(addr))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn new_identity(state: State<'_, AppState>) -> Result<(), String> {
    state.engine.new_identity().await.map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,arti_client=warn,tor_=warn".into()),
        )
        .try_init();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_vpn::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init());
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![HIDDEN_ARG]),
        ))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        // Closing the window keeps Ondu running in the menu bar.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        });
    builder
        .setup(|app| {
            let settings_path = app.path().app_config_dir()?.join("settings.json");
            let data_dir = app.path().app_local_data_dir()?.join("tor");
            let settings = Settings::load(&settings_path);

            let engine = Engine::new(EngineConfig::new(&data_dir));

            // Push status changes to the UI.
            let mut rx = engine.subscribe();
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while rx.changed().await.is_ok() {
                    let status = rx.borrow_and_update().clone();
                    #[cfg(desktop)]
                    desktop::on_status(&handle, &status);
                    let _ = handle.emit("status", status);
                }
            });

            let state = AppState {
                engine,
                settings: Mutex::new(settings),
                settings_path,
                data_dir,
                system_proxy_active: Mutex::new(false),
            };
            let settings = state.settings.lock().unwrap().clone();
            state.engine.set_config(engine_config(&state, &settings));
            #[cfg(desktop)]
            {
                // A crash or force-quit while connected leaves the OS proxy aimed at our now
                // dead port, which breaks all browsing. Clean that up on the next launch.
                let addr = state.engine.config().proxy_addr;
                std::thread::spawn(move || {
                    // Only stale if nothing is serving that port: another running copy of the
                    // app (or the CLI) may legitimately own the proxy right now.
                    let in_use =
                        std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500)).is_ok();
                    if !in_use && freevpn_core::sysproxy::points_to(addr) {
                        tracing::warn!("system proxy still points at {addr} from a previous run; restoring");
                        if let Err(e) = freevpn_core::sysproxy::disable() {
                            tracing::warn!("could not restore system proxy: {e}");
                        }
                    }
                });
            }
            app.manage(state);

            #[cfg(desktop)]
            {
                desktop::setup(app)?;
                // Keep the setting in step with reality (the user may have changed it in
                // System Settings → Login Items).
                let state = app.state::<AppState>();
                let actual = desktop::launch_at_login_enabled(app.handle());
                state.settings.lock().unwrap().launch_at_login = actual;
                if settings.auto_update {
                    desktop::spawn_update_checks(app.handle().clone());
                }
                // `--update`: install any available update and restart (for scripts and tests).
                if std::env::args().any(|a| a == "--update") {
                    let handle = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        match desktop::install_update(&handle).await {
                            Ok(()) => {}
                            Err(e) => eprintln!("update: {e}"),
                        }
                    });
                }
                // Started at login: stay in the menu bar. Otherwise show the window.
                if !std::env::args().any(|a| a == HIDDEN_ARG) {
                    if let Some(w) = app.get_webview_window("main") {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
            }
            if settings.connect_on_launch {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = connect_now(&handle).await {
                        tracing::warn!("connect on launch failed: {e}");
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            save_settings,
            connect,
            regions,
            disconnect,
            new_identity,
            check_update,
            install_update,
            open_link,
            my_ip,
            call_apps,
            test_relay
        ])
        .build(tauri::generate_context!())
        .expect("error while building Ondu")
        .run(|app, event| match event {
            tauri::RunEvent::Exit => {
                // Never leave the OS proxy pointing at a dead port.
                tauri::async_runtime::block_on(shutdown(app));
            }
            // macOS: clicking the Dock icon brings the hidden window back.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            _ => {}
        });
}
