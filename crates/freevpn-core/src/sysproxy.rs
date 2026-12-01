//! Point the operating system's proxy settings at the local Ondu proxy.
//!
//! This is the no-admin "VPN" mode on desktop: browsers and most apps honour the system
//! proxy. Each function is best-effort and returns an error describing what failed.

use crate::{Error, Result};
use std::net::SocketAddr;
use std::process::Command;

#[cfg_attr(target_os = "android", allow(dead_code))]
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
        // Our port speaks SOCKS5 and HTTP, so set all three: apps that only read the HTTP/HTTPS
        // proxy settings (many do) go through Tor too.
        for s in services()? {
            for (set, state) in KINDS {
                cmds.push(vec![set.to_string(), s.clone(), host.clone(), port.clone()]);
                cmds.push(vec![state.to_string(), s.clone(), "on".to_string()]);
            }
        }
        apply(cmds)
    }

    pub fn disable() -> Result<()> {
        let cmds = services()?
            .into_iter()
            .flat_map(|s| KINDS.iter().map(move |(_, state)| vec![state.to_string(), s.clone(), "off".to_string()]))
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
            // Already allowed (see `sudoers_rule`): no prompt.
            if cmds.iter().all(|c| {
                let mut args = vec!["-n", NETWORKSETUP];
                args.extend(c.iter().map(String::as_str));
                run("/usr/bin/sudo", &args).is_ok()
            }) {
                return Ok(());
            }
            // First time: one password prompt that both makes this change and installs a narrow
            // rule so later connects and disconnects never ask again.
            let apple = admin_applescript(&cmds);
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


    /// The shell script run once with admin rights: install the sudoers rule (validated by
    /// visudo first), then make the requested proxy changes.
    fn admin_script(cmds: &[Vec<String>]) -> String {
        let mut script = String::new();
        if let Some(rule) = sudoers_rule() {
            script.push_str(&format!(
                "{{ T=$(/usr/bin/mktemp) && /usr/bin/printf '%s\\n' {} > \"$T\" && /usr/sbin/visudo -cf \"$T\" >/dev/null \
                 && /usr/sbin/chown root:wheel \"$T\" && /bin/chmod 440 \"$T\" && /bin/mv \"$T\" {SUDOERS_FILE}; }} ; ",
                rule.iter().map(|l| shell_quote(l)).collect::<Vec<_>>().join(" ")
            ));
        }
        script.push_str(
            &cmds
                .iter()
                .map(|c| {
                    let quoted: Vec<String> = c.iter().map(|a| shell_quote(a)).collect();
                    format!("{NETWORKSETUP} {}", quoted.join(" "))
                })
                .collect::<Vec<_>>()
                .join("; "),
        );
        script
    }

    fn admin_applescript(cmds: &[Vec<String>]) -> String {
        format!(
            "do shell script \"{}\" with prompt \"Ondu needs your password once to switch your proxy settings. After this, connecting and disconnecting won't ask again.\" with administrator privileges",
            admin_script(cmds).replace('\\', "\\\\").replace('"', "\\\"")
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn admin_script_is_valid_shell_and_applescript() {
            let cmds = vec![
                vec!["-setsocksfirewallproxy".into(), "Wi-Fi".into(), "127.0.0.1".into(), "9150".into()],
                vec!["-setsocksfirewallproxystate".into(), "Bob's \"USB\" LAN".into(), "on".into()],
            ];
            let sh = admin_script(&cmds);
            assert!(sh.contains("visudo -cf"));
            let ok = std::process::Command::new("/bin/sh").args(["-n", "-c", &sh]).status().unwrap();
            assert!(ok.success(), "shell syntax: {sh}");
            let out = std::env::temp_dir().join("ondu-test.scpt");
            let ok = std::process::Command::new("/usr/bin/osacompile")
                .args(["-e", &admin_applescript(&cmds), "-o"])
                .arg(&out)
                .status()
                .unwrap();
            assert!(ok.success(), "AppleScript did not compile");
        }
    }

    const NETWORKSETUP: &str = "/usr/sbin/networksetup";
    /// (set address, set on/off) for SOCKS, HTTP and HTTPS proxies.
    const KINDS: [(&str, &str); 3] = [
        ("-setsocksfirewallproxy", "-setsocksfirewallproxystate"),
        ("-setwebproxy", "-setwebproxystate"),
        ("-setsecurewebproxy", "-setsecurewebproxystate"),
    ];
    const SUDOERS_FILE: &str = "/etc/sudoers.d/ondu";

    /// A sudoers rule letting only the current user run only the proxy commands above (SOCKS,
    /// HTTP, HTTPS: set address and on/off) without a password. Nothing else is granted.
    fn sudoers_rule() -> Option<[String; 2]> {
        let user = std::env::var("USER").ok()?;
        if user.is_empty() || !user.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
            return None;
        }
        Some([
            "# Ondu: switch the macOS proxy settings without asking for a password each time.".to_string(),
            format!(
                "{user} ALL=(root) NOPASSWD: {}",
                KINDS
                    .iter()
                    .flat_map(|(a, b)| [format!("{NETWORKSETUP} {a} *"), format!("{NETWORKSETUP} {b} *")])
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ])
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
