mod settings;

use freevpn_core::{Engine, EngineConfig, Status, TrafficStats};
use serde::Serialize;
use settings::Settings;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

struct AppState {
    engine: Arc<Engine>,
    settings: Mutex<Settings>,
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
}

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
fn snapshot(state: State<'_, AppState>) -> Snapshot {
    Snapshot {
        status: state.engine.status(),
        stats: state.engine.stats(),
        settings: state.settings.lock().unwrap().clone(),
        platform: std::env::consts::OS,
        full_tunnel: FULL_TUNNEL,
        system_proxy_active: *state.system_proxy_active.lock().unwrap(),
    }
}

#[tauri::command]
fn save_settings(state: State<'_, AppState>, settings: Settings) -> Result<(), String> {
    settings.save(&state.settings_path).map_err(|e| e.to_string())?;
    state.engine.set_config(engine_config(&state, &settings));
    *state.settings.lock().unwrap() = settings;
    Ok(())
}

#[tauri::command]
async fn connect(app: AppHandle, state: State<'_, AppState>) -> Result<Option<String>, String> {
    let settings = state.settings.lock().unwrap().clone();
    state.engine.set_config(engine_config(&state, &settings));
    state.engine.start().await.map_err(|e| e.to_string())?;

    match after_connect(&app, &state, &settings).await {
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
        })
        .map_err(|e| e.to_string())?;
    state
        .engine
        .attach_tun_fd(resp.fd, TUN_MTU)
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

async fn shutdown(app: &AppHandle) {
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

#[cfg(desktop)]
fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;

    let show = MenuItem::with_id(app, "show", "Show Ondu", true, None::<&str>)?;
    let toggle = MenuItem::with_id(app, "toggle", "Connect / Disconnect", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &toggle, &quit])?;

    TrayIconBuilder::new()
        .icon(app.default_window_icon().cloned().expect("app icon"))
        .tooltip("Ondu")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            "toggle" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let state = app.state::<AppState>();
                    if matches!(state.engine.status(), Status::Disconnected | Status::Error { .. }) {
                        if let Err(e) = connect(app.clone(), app.state::<AppState>()).await {
                            tracing::warn!("connect failed: {e}");
                        }
                    } else {
                        shutdown(&app).await;
                    }
                });
            }
            "quit" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    shutdown(&app).await;
                    app.exit(0);
                });
            }
            _ => {}
        })
        .build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,arti_client=warn,tor_=warn".into()),
        )
        .try_init();

    tauri::Builder::default()
        .plugin(tauri_plugin_vpn::init())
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
            setup_tray(app)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            save_settings,
            connect,
            regions,
            disconnect,
            new_identity
        ])
        .build(tauri::generate_context!())
        .expect("error while building Ondu")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                // Never leave the OS proxy pointing at a dead port.
                tauri::async_runtime::block_on(shutdown(app));
            }
        });
}
