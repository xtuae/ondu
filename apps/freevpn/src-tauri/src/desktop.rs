//! Desktop-only pieces: menu bar icon and menu, notifications, launch at login, Dock icon
//! and signed auto-updates.

use crate::{AppState, Settings, connect_now, persist_settings, shutdown};
use freevpn_core::Status;
use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Emitter, Manager, Wry};
#[cfg(not(target_os = "macos"))]
use tauri_plugin_notification::NotificationExt;

/// Exit locations offered in the menu, in display order (matches the app's chips).
pub const EXITS: &[(Option<&str>, &str)] = &[
    (None, "Fastest"),
    (Some("nl"), "Netherlands"),
    (Some("de"), "Germany"),
    (Some("se"), "Sweden"),
    (Some("at"), "Austria"),
    (Some("fr"), "France"),
    (Some("no"), "Norway"),
    (Some("ro"), "Romania"),
    (Some("ch"), "Switzerland"),
    (Some("dk"), "Denmark"),
    (Some("lu"), "Luxembourg"),
    (Some("bg"), "Bulgaria"),
    (Some("it"), "Italy"),
    (Some("fi"), "Finland"),
    (Some("gb"), "United Kingdom"),
    (Some("ru"), "Russia"),
    (Some("us"), "United States"),
    (Some("sg"), "Singapore"),
    (Some("ae"), "UAE"),
];

pub fn exit_name(code: Option<&str>) -> String {
    match code {
        None => "the fastest exit".into(),
        Some(c) => EXITS
            .iter()
            .find(|(k, _)| k.is_some_and(|k| k.eq_ignore_ascii_case(c)))
            .map(|(_, n)| n.to_string())
            .unwrap_or_else(|| c.to_uppercase()),
    }
}

/// An update found by the background check, shown in the app and the menu.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub notes: Option<String>,
    /// Release page (only where there's no built-in updater).
    pub url: Option<String>,
}

pub struct Desktop {
    tray: TrayIcon,
    status: MenuItem<Wry>,
    toggle: MenuItem<Wry>,
    identity: MenuItem<Wry>,
    update: MenuItem<Wry>,
    exits: Vec<(Option<String>, CheckMenuItem<Wry>)>,
    exit_menu: Submenu<Wry>,
    pub available: Mutex<Option<UpdateInfo>>,
    last_status: Mutex<&'static str>,
}

const ICON_OFF: &[u8] = include_bytes!("../icons/tray-off.png");
const ICON_ON: &[u8] = include_bytes!("../icons/tray-on.png");
// Same, with a dot while an update is waiting.
const ICON_OFF_UPDATE: &[u8] = include_bytes!("../icons/tray-off-update.png");
const ICON_ON_UPDATE: &[u8] = include_bytes!("../icons/tray-on-update.png");

/// Menu bar icon for the current state: filled when protected, dotted when an update waits.
fn refresh_icon(app: &AppHandle) {
    let Some(d) = app.try_state::<Desktop>() else { return };
    let on = matches!(app.state::<AppState>().engine.status(), Status::Connected { .. });
    let update = d.available.lock().unwrap().is_some();
    let bytes = match (on, update) {
        (true, false) => ICON_ON,
        (false, false) => ICON_OFF,
        (true, true) => ICON_ON_UPDATE,
        (false, true) => ICON_OFF_UPDATE,
    };
    if let Ok(img) = Image::from_bytes(bytes) {
        let _ = d.tray.set_icon(Some(img));
        let _ = d.tray.set_icon_as_template(true);
    }
}

pub fn setup(app: &tauri::App) -> tauri::Result<()> {
    let settings = app.state::<AppState>().settings.lock().unwrap().clone();

    let status = MenuItem::with_id(app, "status", "Not connected", false, None::<&str>)?;
    let toggle = MenuItem::with_id(app, "toggle", "Connect", true, Some("CmdOrCtrl+K"))?;
    let identity = MenuItem::with_id(app, "identity", "New identity", false, None::<&str>)?;

    let exits: Vec<(Option<String>, CheckMenuItem<Wry>)> = EXITS
        .iter()
        .map(|(code, name)| {
            let id = format!("exit:{}", code.unwrap_or("any"));
            let checked = settings.exit_country.as_deref().map(str::to_ascii_lowercase) == code.map(String::from);
            CheckMenuItem::with_id(app, id, *name, true, checked, None::<&str>).map(|i| (code.map(String::from), i))
        })
        .collect::<tauri::Result<_>>()?;
    let exit_refs: Vec<&dyn IsMenuItem<Wry>> = exits.iter().map(|(_, i)| i as &dyn IsMenuItem<Wry>).collect();
    let exit_menu = Submenu::with_id_and_items(app, "exits", "Exit location", true, &exit_refs)?;

    let open = MenuItem::with_id(app, "open", "Open Ondu", true, None::<&str>)?;
    let prefs = MenuItem::with_id(app, "settings", "Settings…", true, Some("CmdOrCtrl+,"))?;
    let update = MenuItem::with_id(app, "update", "Check for updates…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Ondu", true, Some("CmdOrCtrl+Q"))?;
    let sep = || PredefinedMenuItem::separator(app);

    let menu = Menu::with_items(
        app,
        &[
            &status, &toggle, &sep()?, &exit_menu, &identity, &sep()?, &open, &prefs, &update, &sep()?, &quit,
        ],
    )?;

    let tray = TrayIconBuilder::with_id("ondu")
        .icon(Image::from_bytes(ICON_OFF)?)
        .icon_as_template(true)
        .tooltip("Ondu: not connected")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(on_menu)
        .build(app)?;

    app.manage(Desktop {
        tray,
        status,
        toggle,
        identity,
        update,
        exits,
        exit_menu,
        available: Mutex::new(None),
        last_status: Mutex::new("disconnected"),
    });

    apply_dock(app.handle(), settings.show_in_dock);
    if settings.notifications {
        request_notification_permission();
    }
    Ok(())
}

fn show_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn on_menu(app: &AppHandle, event: tauri::menu::MenuEvent) {
    let id = event.id.as_ref().to_string();
    match id.as_str() {
        "open" => show_window(app),
        "settings" => {
            show_window(app);
            let _ = app.emit("open-settings", ());
        }
        "toggle" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                if matches!(state.engine.status(), Status::Disconnected | Status::Error { .. }) {
                    if let Err(e) = connect_now(&app).await {
                        tracing::warn!("connect failed: {e}");
                    }
                } else {
                    shutdown(&app).await;
                }
            });
        }
        "identity" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if app.state::<AppState>().engine.new_identity().await.is_ok() {
                    notify(&app, "New identity", "New connections now use a different exit.");
                }
            });
        }
        "update" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let available = app.state::<Desktop>().available.lock().unwrap().clone();
                if available.is_some() {
                    show_window(&app);
                    let _ = app.emit("open-update", ());
                } else {
                    match check_for_update(&app).await {
                        Ok(Some(_)) => {
                            show_window(&app);
                            let _ = app.emit("open-update", ());
                        }
                        Ok(None) => notify_always(&app, "Ondu is up to date", &format!("Version {} is the latest.", app.package_info().version)),
                        Err(e) => notify_always(&app, "Couldn't check for updates", &e),
                    }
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
        other if other.starts_with("exit:") => {
            let code = other.trim_start_matches("exit:");
            let code = (code != "any").then(|| code.to_string());
            let state = app.state::<AppState>();
            let connected = !matches!(state.engine.status(), Status::Disconnected | Status::Error { .. });
            if !connected {
                let mut s = state.settings.lock().unwrap().clone();
                s.exit_country = code;
                if let Err(e) = persist_settings(app, &state, s) {
                    tracing::warn!("could not save settings: {e}");
                }
                let _ = app.emit("settings-changed", ());
            }
            // Re-sync the check marks either way (a click toggles the clicked item).
            sync_exits(app);
        }
        _ => {}
    }
}

fn sync_exits(app: &AppHandle) {
    let Some(d) = app.try_state::<Desktop>() else { return };
    let current = app.state::<AppState>().settings.lock().unwrap().exit_country.clone();
    let current = current.map(|c| c.to_ascii_lowercase());
    for (code, item) in &d.exits {
        let _ = item.set_checked(*code == current);
    }
}

/// Called for every engine status change: menu bar icon, menu text, notifications.
pub fn on_status(app: &AppHandle, status: &Status) {
    let Some(d) = app.try_state::<Desktop>() else { return };
    let exit = app.state::<AppState>().settings.lock().unwrap().exit_country.clone();
    let name = exit_name(exit.as_deref());
    let (key, line, toggle, icon, tip) = match status {
        Status::Connected { .. } => ("connected", format!("Connected · {}", title_case_exit(&name)), "Disconnect", ICON_ON, "Ondu: protected"),
        Status::Connecting { progress, .. } => (
            "connecting",
            format!("Connecting… {}%", (progress * 100.0).round() as u32),
            "Cancel",
            ICON_OFF,
            "Ondu: connecting",
        ),
        Status::Error { .. } => ("error", "Connection failed".to_string(), "Connect", ICON_OFF, "Ondu: not connected"),
        Status::Disconnected => ("disconnected", "Not connected".to_string(), "Connect", ICON_OFF, "Ondu: not connected"),
    };
    let _ = d.status.set_text(&line);
    let _ = d.toggle.set_text(toggle);
    let _ = d.identity.set_enabled(key == "connected");
    let _ = d.exit_menu.set_enabled(key == "disconnected" || key == "error");
    let _ = icon;
    refresh_icon(app);
    let _ = d.tray.set_tooltip(Some(tip));

    // Notify on transitions only (progress updates arrive many times a second).
    let prev = std::mem::replace(&mut *d.last_status.lock().unwrap(), key);
    if prev == key {
        return;
    }
    match status {
        Status::Connected { .. } => notify(app, "Connected", &format!("Your traffic now goes through Tor, leaving from {name}.")),
        Status::Error { message } => notify(app, "Couldn't connect", message),
        Status::Disconnected if prev == "connected" => notify(app, "Disconnected", "Your traffic no longer goes through Tor."),
        _ => {}
    }
}

fn title_case_exit(name: &str) -> String {
    if name == "the fastest exit" { "fastest exit".into() } else { name.to_string() }
}

/// A notification, unless the user turned them off or is already looking at the app.
pub fn notify(app: &AppHandle, title: &str, body: &str) {
    if !app.state::<AppState>().settings.lock().unwrap().notifications {
        return;
    }
    let focused = app
        .get_webview_window("main")
        .map(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false))
        .unwrap_or(false);
    if !focused {
        notify_always(app, title, body);
    }
}

/// A notification in reply to something the user just asked for from the menu.
fn notify_always(app: &AppHandle, title: &str, body: &str) {
    // macOS: the plugin uses the deprecated NSUserNotificationCenter, which recent macOS
    // versions silently ignore. Use UNUserNotificationCenter instead.
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        mac_notify::show(title, body);
    }
    #[cfg(not(target_os = "macos"))]
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        tracing::warn!("notification failed: {e}");
    }
}

/// Ask macOS for permission to show notifications (prompts once; later calls are silent).
pub fn request_notification_permission() {
    #[cfg(target_os = "macos")]
    mac_notify::request_permission();
}

#[cfg(target_os = "macos")]
mod mac_notify {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest, UNNotificationSound,
        UNUserNotificationCenter,
    };
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    /// Set once macOS grants Ondu notification permission. Apps that aren't signed with an
    /// Apple Developer ID are refused ("Notifications are not allowed for this application");
    /// those notifications go through AppleScript's `display notification` instead.
    static ALLOWED: AtomicBool = AtomicBool::new(false);

    pub fn request_permission() {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let done = RcBlock::new(|granted: Bool, err: *mut NSError| {
            if let Some(err) = unsafe { err.as_ref() } {
                tracing::info!("notification permission: {} (using AppleScript notifications)", err.localizedDescription());
            } else {
                tracing::info!("notification permission granted: {}", granted.as_bool());
                ALLOWED.store(granted.as_bool(), Ordering::SeqCst);
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &done,
        );
    }

    pub fn show(title: &str, body: &str) {
        if !ALLOWED.load(Ordering::SeqCst) {
            return show_applescript(title, body);
        }
        static N: AtomicU64 = AtomicU64::new(0);
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        content.setSound(Some(&UNNotificationSound::defaultSound()));
        let id = NSString::from_str(&format!("ondu-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
        let done = RcBlock::new(|err: *mut NSError| {
            if let Some(err) = unsafe { err.as_ref() } {
                tracing::warn!("notification failed: {}", err.localizedDescription());
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, Some(&done));
    }

    fn show_applescript(title: &str, body: &str) {
        let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{}\" with title \"Ondu\" subtitle \"{}\"", q(body), q(title));
        std::thread::spawn(move || {
            match std::process::Command::new("/usr/bin/osascript").args(["-e", &script]).output() {
                Ok(o) if !o.status.success() => {
                    tracing::warn!("notification failed: {}", String::from_utf8_lossy(&o.stderr).trim())
                }
                Err(e) => tracing::warn!("notification failed: {e}"),
                _ => {}
            }
        });
    }
}

/// Apply settings that live outside our own process: launch at login and the Dock icon.
pub fn apply_settings(app: &AppHandle, old: &Settings, new: &Settings) -> Result<(), String> {
    if old.launch_at_login != new.launch_at_login {
        use tauri_plugin_autostart::ManagerExt;
        let al = app.autolaunch();
        let r = if new.launch_at_login { al.enable() } else { al.disable() };
        r.map_err(|e| format!("couldn't change launch at login: {e}"))?;
    }
    if !old.notifications && new.notifications {
        request_notification_permission();
    }
    if old.show_in_dock != new.show_in_dock {
        apply_dock(app, new.show_in_dock);
    }
    if !old.auto_update && new.auto_update {
        spawn_update_checks(app.clone());
    }
    sync_exits(app);
    Ok(())
}

pub fn launch_at_login_enabled(app: &AppHandle) -> bool {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().unwrap_or(false)
}

fn apply_dock(app: &AppHandle, show: bool) {
    #[cfg(target_os = "macos")]
    {
        let policy = if show { tauri::ActivationPolicy::Regular } else { tauri::ActivationPolicy::Accessory };
        let _ = app.set_activation_policy(policy);
        if !show {
            // Switching to menu-bar-only can hide the window; bring it back if it was open.
            if let Some(w) = app.get_webview_window("main") {
                if w.is_visible().unwrap_or(false) {
                    let _ = w.set_focus();
                }
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, show);
}

/* ---------- Updates ---------- */

/// Check the update feed once. Remembers the result for the app and the menu.
pub async fn check_for_update(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;
    let info = update.map(|u| UpdateInfo { version: u.version.clone(), notes: u.body.clone(), url: None });
    let d = app.state::<Desktop>();
    let was = d.available.lock().unwrap().clone();
    *d.available.lock().unwrap() = info.clone();
    refresh_icon(app);
    match &info {
        Some(i) => {
            let _ = d.update.set_text(format!("Update to {}…", i.version));
            let _ = app.emit("update-available", i.clone());
            if was.as_ref().map(|w| &w.version) != Some(&i.version) {
                notify(app, "Update available", &format!("Ondu {} is ready to install.", i.version));
            }
        }
        None => {
            let _ = d.update.set_text("Check for updates…");
        }
    }
    Ok(info)
}

/// Download, verify (signature), install, then restart into the new version.
pub async fn install_update(app: &AppHandle) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Ondu is already up to date")?;
    let _ = app.emit("update-progress", 0.0);
    let total = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let handle = app.clone();
    // `download` checks the signature against the public key built into the app before
    // returning the bytes; nothing unsigned gets this far.
    let bytes = update
        .download(
            move |chunk, len| {
                let got = total.fetch_add(chunk as u64, std::sync::atomic::Ordering::Relaxed) + chunk as u64;
                if let Some(len) = len.filter(|l| *l > 0) {
                    let _ = handle.emit("update-progress", got as f64 / len as f64);
                }
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    tokio::task::spawn_blocking(move || macos_install::install(&bytes))
        .await
        .map_err(|e| e.to_string())??;
    #[cfg(not(target_os = "macos"))]
    update.install(bytes).map_err(|e| e.to_string())?;
    // Restore the OS proxy before the old process goes away.
    shutdown(app).await;
    app.restart();
}

/// Check shortly after launch, then every six hours, while auto-update is on.
pub fn spawn_update_checks(app: AppHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        loop {
            if !app.state::<AppState>().settings.lock().unwrap().auto_update {
                break;
            }
            match check_for_update(&app).await {
                Ok(Some(info)) => prompt_update(&app, &info),
                Ok(None) => {}
                Err(e) => tracing::info!("update check failed: {e}"),
            }
            tokio::time::sleep(Duration::from_secs(6 * 60 * 60)).await;
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
}

/// Install a verified update over the running .app on macOS.
///
/// The updater plugin (2.12) unpacks into the system temp folder and then `rename`s the app into
/// place, which fails with "Cross-device link" when Ondu lives on another disk (an external
/// drive, a second volume). Here the update is unpacked next to the app, so the swap is a rename
/// on one disk; if that folder isn't writable, the move happens behind the macOS admin prompt.
#[cfg(target_os = "macos")]
mod macos_install {
    use std::path::{Path, PathBuf};

    pub fn install(tar_gz: &[u8]) -> Result<(), String> {
        let app = current_app()?;
        let dir = app.parent().ok_or("app has no parent folder")?;
        let staging = dir.join(format!(".ondu-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        match std::fs::create_dir(&staging) {
            Ok(()) => {
                let r = swap_in_place(tar_gz, &app, &staging);
                let _ = std::fs::remove_dir_all(&staging);
                r
            }
            // Can't write next to the app (e.g. /Applications without admin rights).
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => with_admin(tar_gz, &app),
            Err(e) => Err(format!("couldn't prepare the update: {e}")),
        }?;
        let _ = std::process::Command::new("/usr/bin/touch").arg(&app).status();
        Ok(())
    }

    /// The running bundle: …/Ondu.app/Contents/MacOS/<exe>.
    fn current_app() -> Result<PathBuf, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let app = exe.ancestors().nth(3).ok_or("unexpected app layout")?.to_path_buf();
        if app.extension().and_then(|e| e.to_str()) != Some("app") {
            return Err(format!("not running from an .app bundle ({})", app.display()));
        }
        Ok(app)
    }

    /// Unpack the archive's single top-level `X.app/` into `into` (without that first component).
    fn unpack(tar_gz: &[u8], into: &Path) -> Result<(), String> {
        std::fs::create_dir_all(into).map_err(|e| e.to_string())?;
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(tar_gz));
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let rel: PathBuf = entry.path().map_err(|e| e.to_string())?.iter().skip(1).collect();
            if rel.as_os_str().is_empty() {
                continue;
            }
            let target = into.join(&rel);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            entry.unpack(&target).map_err(|e| format!("couldn't unpack the update: {e}"))?;
        }
        Ok(())
    }

    fn swap_in_place(tar_gz: &[u8], app: &Path, staging: &Path) -> Result<(), String> {
        let new_app = staging.join("new.app");
        let old_app = staging.join("old.app");
        unpack(tar_gz, &new_app)?;
        match std::fs::rename(app, &old_app) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                return with_admin_from(&new_app, app);
            }
            Err(e) => return Err(format!("couldn't move the current app aside: {e}")),
        }
        if let Err(e) = std::fs::rename(&new_app, app) {
            // Put the old version back so Ondu still opens.
            let _ = std::fs::rename(&old_app, app);
            return Err(format!("couldn't move the new app into place: {e}"));
        }
        Ok(())
    }

    fn with_admin(tar_gz: &[u8], app: &Path) -> Result<(), String> {
        let tmp = std::env::temp_dir().join(format!("ondu-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let new_app = tmp.join("new.app");
        unpack(tar_gz, &new_app)?;
        let r = with_admin_from(&new_app, app);
        let _ = std::fs::remove_dir_all(&tmp);
        r
    }

    /// `mv` copies across disks when it has to, unlike rename().
    fn with_admin_from(new_app: &Path, app: &Path) -> Result<(), String> {
        let q = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
        let script = format!("/bin/rm -rf {app} && /bin/mv -f {new} {app}", app = q(app), new = q(new_app));
        let apple = format!(
            "do shell script \"{}\" with prompt \"Ondu needs your password to install its update.\" with administrator privileges",
            script.replace('\\', "\\\\").replace('"', "\\\"")
        );
        let out = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", &apple])
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!("couldn't install the update: {}", String::from_utf8_lossy(&out.stderr).trim()))
        }
    }
}

/// Ask once per version, in a native dialog, whether to install a new version now. Unlike
/// notifications this needs no permission, so it works for apps without an Apple Developer ID.
fn prompt_update(app: &AppHandle, info: &UpdateInfo) {
    use std::sync::Mutex;
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    static PROMPTED: Mutex<Option<String>> = Mutex::new(None);
    {
        let mut last = PROMPTED.lock().unwrap();
        if last.as_deref() == Some(info.version.as_str()) {
            return;
        }
        *last = Some(info.version.clone());
    }
    let current = app.package_info().version.to_string();
    let handle = app.clone();
    // A background app's dialog can stay invisible on macOS, so bring the window forward
    // (it shows the update banner too) and attach the dialog to it as a sheet.
    show_window(app);
    let _ = app.emit("open-update", ());
    let mut dialog = app.dialog().message(format!(
            "Ondu {} is available. You have {current}.\n\nInstalling takes a few seconds and restarts Ondu. If you're connected, you'll be reconnected after the restart only if \"Connect when Ondu opens\" is on.",
            info.version
    ));
    if let Some(w) = app.get_webview_window("main") {
        dialog = dialog.parent(&w);
    }
    dialog
        .title("Update available")
        .kind(MessageDialogKind::Info)
        .buttons(MessageDialogButtons::OkCancelCustom("Install & Restart".into(), "Later".into()))
        .show(move |install| {
            if install {
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = install_update(&handle).await {
                        tracing::warn!("update failed: {e}");
                        let _ = handle.emit("update-error", e);
                    }
                });
            }
        });
}
