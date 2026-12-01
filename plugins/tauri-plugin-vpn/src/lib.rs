//! Bridges FreeVPN to Android's `VpnService`.
//!
//! The Kotlin side asks the user for VPN permission, builds the TUN interface (excluding
//! FreeVPN itself so Tor's own traffic doesn't loop back), and hands the raw file
//! descriptor to Rust, where `freevpn-core` routes every packet through Tor.
//!
//! On desktop every method returns [`Error::Unsupported`].

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("VPN mode is only available on Android")]
    Unsupported,
    #[cfg(mobile)]
    #[error(transparent)]
    PluginInvoke(#[from] tauri::plugin::mobile::PluginInvokeError),
}

impl Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRequest {
    pub mtu: u16,
    pub session_name: String,
    /// Package names that skip the tunnel (their traffic, including UDP, goes direct).
    pub bypass_apps: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct InstalledRequest {
    packages: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct InstalledResponse {
    installed: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartResponse {
    /// Detached TUN file descriptor; the caller owns it and must close it.
    pub fd: i32,
}

#[derive(Debug, Clone, Deserialize)]
struct PrepareResponse {
    granted: bool,
}

pub struct Vpn<R: Runtime> {
    #[cfg(mobile)]
    handle: tauri::plugin::PluginHandle<R>,
    #[cfg(not(mobile))]
    _marker: std::marker::PhantomData<fn() -> R>,
}

impl<R: Runtime> Vpn<R> {
    /// Ask for VPN permission (shows the system consent dialog the first time).
    pub fn prepare(&self) -> Result<bool> {
        #[cfg(mobile)]
        {
            let r: PrepareResponse = self.handle.run_mobile_plugin("prepare", ())?;
            Ok(r.granted)
        }
        #[cfg(not(mobile))]
        {
            let _ = PrepareResponse { granted: false }.granted;
            Err(Error::Unsupported)
        }
    }

    /// Establish the TUN interface and return its file descriptor.
    pub fn start(&self, req: StartRequest) -> Result<StartResponse> {
        #[cfg(mobile)]
        {
            Ok(self.handle.run_mobile_plugin("start", req)?)
        }
        #[cfg(not(mobile))]
        {
            let _ = req;
            Err(Error::Unsupported)
        }
    }

    /// Which of `packages` are installed. Only packages declared under `<queries>` in the
    /// plugin's manifest can be seen.
    pub fn installed(&self, packages: Vec<String>) -> Result<Vec<String>> {
        #[cfg(mobile)]
        {
            let r: InstalledResponse = self.handle.run_mobile_plugin("installed", InstalledRequest { packages })?;
            Ok(r.installed)
        }
        #[cfg(not(mobile))]
        {
            let _ = InstalledRequest { packages };
            let _ = |r: InstalledResponse| r.installed;
            Err(Error::Unsupported)
        }
    }

    /// Tear down the VPN service.
    pub fn stop(&self) -> Result<()> {
        #[cfg(mobile)]
        {
            Ok(self.handle.run_mobile_plugin("stop", ())?)
        }
        #[cfg(not(mobile))]
        {
            Err(Error::Unsupported)
        }
    }
}

/// Extension trait: `app.vpn()`.
pub trait VpnExt<R: Runtime> {
    fn vpn(&self) -> &Vpn<R>;
}

impl<R: Runtime, T: Manager<R>> VpnExt<R> for T {
    fn vpn(&self) -> &Vpn<R> {
        self.state::<Vpn<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("vpn")
        .setup(|app, _api| {
            #[cfg(target_os = "android")]
            let vpn = Vpn {
                handle: _api.register_android_plugin("org.freevpn.vpn", "VpnPlugin")?,
            };
            #[cfg(target_os = "ios")]
            let vpn: Vpn<R> = return Err("iOS is not supported yet".into());
            #[cfg(not(mobile))]
            let vpn = Vpn::<R> {
                _marker: std::marker::PhantomData,
            };
            app.manage(vpn);
            Ok(())
        })
        .build()
}
