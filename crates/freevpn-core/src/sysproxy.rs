//! Point the operating system's proxy settings at the local Ondu proxy.
//!
//! This is the no-admin "VPN" mode on desktop: browsers and most apps honour the system
//! proxy. Each function is best-effort and returns an error describing what failed.

use crate::{Error, Result};
use std::net::SocketAddr;
use std::process::Command;

fn run(cmd: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| Error::Other(format!("{cmd}: {e}")))?;
    if !out.status.success() {
        // Some tools (macOS networksetup) print their errors to stdout.
        let mut msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if msg.is_empty() {
            msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
        }
        return Err(Error::Other(format!("{cmd} {}: {msg}", args.join(" "))));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Enable the system proxy, pointing at `addr`.
pub fn enable(addr: SocketAddr) -> Result<()> {
    imp::enable(addr)
}

/// Restore direct connections.
pub fn disable() -> Result<()> {
    imp::disable()
}

/// True if the OS proxy is currently switched on and pointing at `addr`. Used at startup to
/// clean up after a crash or force-quit, which would otherwise leave the OS proxy aimed at a
/// dead port and break all browsing.
pub fn points_to(addr: SocketAddr) -> bool {
    imp::points_to(addr)
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;

    fn services() -> Result<Vec<String>> {
        let out = run("networksetup", &["-listallnetworkservices"])?;
        // First line is a notice; disabled services are prefixed with '*'.
        Ok(out
            .lines()
            .skip(1)
            .filter(|l| !l.starts_with('*') && !l.trim().is_empty())
            .map(str::to_string)
            .collect())
    }

    pub fn enable(addr: SocketAddr) -> Result<()> {
        let (host, port) = (addr.ip().to_string(), addr.port().to_string());
        let mut cmds = Vec::new();
        for s in services()? {
            cmds.push(vec!["-setsocksfirewallproxy".to_string(), s.clone(), host.clone(), port.clone()]);
            cmds.push(vec!["-setsocksfirewallproxystate".to_string(), s, "on".to_string()]);
        }
        apply(cmds)
    }

    pub fn disable() -> Result<()> {
        let cmds = services()?
            .into_iter()
            .map(|s| vec!["-setsocksfirewallproxystate".to_string(), s, "off".to_string()])
            .collect();
        apply(cmds)
    }

    /// Run every networksetup command. Recent macOS versions require admin rights for proxy
    /// changes; in that case all commands are re-run in one batch behind the standard macOS
    /// password prompt. One failing service (e.g. Thunderbolt Bridge) doesn't stop the rest.
    fn apply(cmds: Vec<Vec<String>>) -> Result<()> {
        let mut needs_admin = false;
        let mut errors = Vec::new();
        for c in &cmds {
            let args: Vec<&str> = c.iter().map(String::as_str).collect();
            if let Err(e) = run("networksetup", &args) {
                let e = e.to_string();
                if e.contains("admin") {
                    needs_admin = true;
                    break;
                }
                errors.push(e);
            }
        }
        if needs_admin {
            let script = cmds
                .iter()
                .map(|c| {
                    let quoted: Vec<String> = c.iter().map(|a| shell_quote(a)).collect();
                    format!("/usr/sbin/networksetup {}", quoted.join(" "))
                })
                .collect::<Vec<_>>()
                .join("; ");
            let apple = format!(
                "do shell script \"{}\" with prompt \"Ondu wants to change your proxy settings.\" with administrator privileges",
                script.replace('\\', "\\\\").replace('"', "\\\"")
            );
            run("osascript", &["-e", &apple])?;
            return Ok(());
        }
        // Only an error if nothing could be changed at all.
        if !errors.is_empty() && errors.len() == cmds.len() {
            return Err(Error::Other(errors.join("; ")));
        }
        Ok(())
    }

    pub fn points_to(addr: SocketAddr) -> bool {
        let Ok(list) = services() else { return false };
        list.iter().any(|s| {
            let Ok(out) = run("networksetup", &["-getsocksfirewallproxy", s]) else { return false };
            let field = |k: &str| {
                out.lines()
                    .find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()))
                    .unwrap_or_default()
            };
            field("Enabled:") == "Yes"
                && field("Server:") == addr.ip().to_string()
                && field("Port:") == addr.port().to_string()
        })
    }

    fn shell_quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";

    pub fn enable(addr: SocketAddr) -> Result<()> {
        // Our port speaks HTTP CONNECT as well as SOCKS5, so a plain HTTP proxy entry works
        // for WinINET/WinHTTP apps, Edge, Chrome and the Store.
        run(
            "reg",
            &[
                "add",
                KEY,
                "/v",
                "ProxyServer",
                "/t",
                "REG_SZ",
                "/d",
                &addr.to_string(),
                "/f",
            ],
        )?;
        run(
            "reg",
            &["add", KEY, "/v", "ProxyOverride", "/t", "REG_SZ", "/d", "<local>", "/f"],
        )?;
        run(
            "reg",
            &["add", KEY, "/v", "ProxyEnable", "/t", "REG_DWORD", "/d", "1", "/f"],
        )?;
        Ok(())
    }

    pub fn disable() -> Result<()> {
        run(
            "reg",
            &["add", KEY, "/v", "ProxyEnable", "/t", "REG_DWORD", "/d", "0", "/f"],
        )?;
        Ok(())
    }

    pub fn points_to(addr: SocketAddr) -> bool {
        let enabled = run("reg", &["query", KEY, "/v", "ProxyEnable"])
            .map(|o| o.contains("0x1"))
            .unwrap_or(false);
        let server = run("reg", &["query", KEY, "/v", "ProxyServer"])
            .map(|o| o.contains(&addr.to_string()))
            .unwrap_or(false);
        enabled && server
    }
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
mod imp {
    use super::*;

    // GNOME (and most GTK desktops). KDE users can point "System Settings > Proxy" at the
    // same SOCKS address; we try kwriteconfig as a fallback.
    pub fn enable(addr: SocketAddr) -> Result<()> {
        let (host, port) = (addr.ip().to_string(), addr.port().to_string());
        let gnome = run("gsettings", &["set", "org.gnome.system.proxy.socks", "host", &host])
            .and_then(|_| run("gsettings", &["set", "org.gnome.system.proxy.socks", "port", &port]))
            .and_then(|_| run("gsettings", &["set", "org.gnome.system.proxy", "mode", "manual"]));
        if gnome.is_ok() {
            return Ok(());
        }
        let kde = run(
            "kwriteconfig5",
            &[
                "--file",
                "kioslaverc",
                "--group",
                "Proxy Settings",
                "--key",
                "socksProxy",
                &format!("socks://{host} {port}"),
            ],
        )
        .and_then(|_| {
            run(
                "kwriteconfig5",
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "ProxyType",
                    "1",
                ],
            )
        });
        kde.map(|_| ()).or(gnome.map(|_| ()))
    }

    pub fn disable() -> Result<()> {
        let gnome = run("gsettings", &["set", "org.gnome.system.proxy", "mode", "none"]);
        if gnome.is_ok() {
            return Ok(());
        }
        run(
            "kwriteconfig5",
            &[
                "--file",
                "kioslaverc",
                "--group",
                "Proxy Settings",
                "--key",
                "ProxyType",
                "0",
            ],
        )
        .map(|_| ())
    }

    pub fn points_to(addr: SocketAddr) -> bool {
        let get = |schema: &str, key: &str| {
            run("gsettings", &["get", schema, key])
                .map(|o| o.trim().trim_matches('\'').to_string())
                .unwrap_or_default()
        };
        get("org.gnome.system.proxy", "mode") == "manual"
            && get("org.gnome.system.proxy.socks", "host") == addr.ip().to_string()
            && get("org.gnome.system.proxy.socks", "port") == addr.port().to_string()
    }
}

#[cfg(target_os = "android")]
mod imp {
    use super::*;
    // Android uses the VpnService/TUN path instead.
    pub fn enable(_: SocketAddr) -> Result<()> {
        Err(Error::Other("system proxy is not used on Android".into()))
    }
    pub fn disable() -> Result<()> {
        Ok(())
    }
    pub fn points_to(_: SocketAddr) -> bool {
        false
    }
}
