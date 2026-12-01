//! A small "mixed" proxy: SOCKS5 and HTTP (CONNECT + absolute-form requests) on one port.
//!
//! Every accepted connection is forwarded over Tor via [`TorClient::connect`]. Host names
//! are passed to the Tor exit unresolved, so DNS never touches the local network.
//!
//! Exception: destinations on this machine or the local network (localhost, loopback and
//! private/link-local addresses) are connected directly. They never leave the device or LAN,
//! Tor can't reach them anyway, and apps that send everything to the system proxy (dev
//! servers on localhost, printers, router pages) would otherwise break while connected.

use crate::stats::{Counted, Counters};
use arti_client::{DataStream, ErrorKind, HasKind, IntoTorAddr, StreamPrefs, TorClient};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tor_rtcompat::PreferredRuntime;
use tracing::{debug, warn};

/// A Tor client plus the stream preferences (e.g. exit country) applied to every stream.
pub(crate) struct Tor {
    pub client: Arc<TorClient<PreferredRuntime>>,
    pub prefs: StreamPrefs,
}

impl Tor {
    pub async fn connect<A: IntoTorAddr>(&self, target: A) -> arti_client::Result<DataStream> {
        self.client.connect_with_prefs(target, &self.prefs).await
    }
}

/// Either a Tor stream or, for local destinations, a direct TCP connection.
trait Upstream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Upstream for T {}
type Stream = Pin<Box<dyn Upstream>>;

/// True for destinations that stay on this machine or the local network.
fn is_local(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h == "localhost" || h.ends_with(".localhost") {
        return true;
    }
    match h.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified(),
        Ok(IpAddr::V6(ip)) => {
            let seg0 = ip.segments()[0];
            ip.is_loopback()
                || ip.is_unspecified()
                || (seg0 & 0xfe00) == 0xfc00 // unique local fc00::/7
                || (seg0 & 0xffc0) == 0xfe80 // link-local fe80::/10
                || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback() || v4.is_private())
        }
        Err(_) => false,
    }
}

/// Open a stream to `host:port`: directly for local destinations, otherwise over Tor.
/// The error carries a SOCKS5 reply code.
async fn open(client: &Tor, host: &str, port: u16) -> Result<Stream, (u8, String)> {
    if is_local(host) {
        let target = if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
            "127.0.0.1"
        } else {
            host.trim_start_matches('[').trim_end_matches(']')
        };
        return TcpStream::connect((target, port))
            .await
            .map(|s| Box::pin(s) as Stream)
            .map_err(|e| (0x05, format!("local connect to {host}:{port} failed: {e}")));
    }
    client
        .connect((host, port))
        .await
        .map(|s| Box::pin(s) as Stream)
        .map_err(|e| (socks_error_code(&e), format!("tor connect to {host}:{port} failed: {e}")))
}

/// The Tor client currently used for new streams. Swapped on "new identity".
pub(crate) type SharedClient = Arc<RwLock<Arc<Tor>>>;

const MAX_HTTP_HEADER: usize = 16 * 1024;

pub(crate) async fn serve(
    listener: TcpListener,
    client: SharedClient,
    counters: Arc<Counters>,
    shutdown: CancellationToken,
) {
    loop {
        let (sock, peer) = tokio::select! {
            _ = shutdown.cancelled() => break,
            res = listener.accept() => match res {
                Ok(v) => v,
                Err(e) => { warn!("accept failed: {e}"); continue; }
            },
        };
        let client = client.read().expect("client lock poisoned").clone();
        let counters = counters.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            let _guard = counters.open();
            let sock = Counted::new(sock, counters);
            tokio::select! {
                _ = shutdown.cancelled() => {}
                res = handle(sock, &client) => if let Err(e) = res {
                    debug!("connection from {peer} ended: {e}");
                },
            }
        });
    }
}

async fn handle(mut sock: Counted<TcpStream>, client: &Tor) -> std::io::Result<()> {
    let mut first = [0u8; 1];
    sock.read_exact(&mut first).await?;
    match first[0] {
        0x05 => socks5(sock, client).await,
        b'A'..=b'Z' => http(sock, first[0], client).await,
        other => Err(std::io::Error::other(format!(
            "unsupported protocol (first byte {other:#x})"
        ))),
    }
}

// ---------------------------------------------------------------------------------------
// SOCKS5 (RFC 1928), no authentication; CONNECT only.
// ---------------------------------------------------------------------------------------

async fn socks5<S: AsyncRead + AsyncWrite + Unpin>(mut sock: S, client: &Tor) -> std::io::Result<()> {
    let n = sock.read_u8().await? as usize;
    let mut methods = vec![0u8; n];
    sock.read_exact(&mut methods).await?;
    // Accept "no auth" (0x00) and also username/password (0x02), which many apps use
    // purely for stream isolation; we accept any credentials.
    if methods.contains(&0x00) {
        sock.write_all(&[0x05, 0x00]).await?;
    } else if methods.contains(&0x02) {
        sock.write_all(&[0x05, 0x02]).await?;
        let _ver = sock.read_u8().await?;
        let ulen = sock.read_u8().await? as usize;
        let mut skip = vec![0u8; ulen];
        sock.read_exact(&mut skip).await?;
        let plen = sock.read_u8().await? as usize;
        let mut skip = vec![0u8; plen];
        sock.read_exact(&mut skip).await?;
        sock.write_all(&[0x01, 0x00]).await?;
    } else {
        sock.write_all(&[0x05, 0xFF]).await?;
        return Err(std::io::Error::other("no acceptable SOCKS auth method"));
    }

    let mut hdr = [0u8; 4];
    sock.read_exact(&mut hdr).await?;
    let [ver, cmd, _rsv, atyp] = hdr;
    if ver != 0x05 {
        return Err(std::io::Error::other("bad SOCKS version"));
    }
    let host = match atyp {
        0x01 => {
            let mut b = [0u8; 4];
            sock.read_exact(&mut b).await?;
            Ipv4Addr::from(b).to_string()
        }
        0x04 => {
            let mut b = [0u8; 16];
            sock.read_exact(&mut b).await?;
            Ipv6Addr::from(b).to_string()
        }
        0x03 => {
            let len = sock.read_u8().await? as usize;
            let mut b = vec![0u8; len];
            sock.read_exact(&mut b).await?;
            String::from_utf8(b).map_err(|_| std::io::Error::other("bad host name"))?
        }
        _ => {
            socks_reply(&mut sock, 0x08).await?;
            return Err(std::io::Error::other("bad address type"));
        }
    };
    let port = sock.read_u16().await?;

    if cmd != 0x01 {
        socks_reply(&mut sock, 0x07).await?;
        return Err(std::io::Error::other(format!("unsupported SOCKS command {cmd}")));
    }

    match open(client, &host, port).await {
        Ok(mut stream) => {
            socks_reply(&mut sock, 0x00).await?;
            pipe(&mut sock, &mut stream).await
        }
        Err((code, msg)) => {
            socks_reply(&mut sock, code).await?;
            Err(std::io::Error::other(msg))
        }
    }
}

async fn socks_reply<S: AsyncWrite + Unpin>(sock: &mut S, code: u8) -> std::io::Result<()> {
    sock.write_all(&[0x05, code, 0x00, 0x01, 0, 0, 0, 0, 0, 0]).await
}

fn socks_error_code(e: &arti_client::Error) -> u8 {
    match e.kind() {
        ErrorKind::RemoteConnectionRefused => 0x05,
        ErrorKind::RemoteHostNotFound | ErrorKind::OnionServiceNotFound => 0x04,
        ErrorKind::RemoteNetworkTimeout | ErrorKind::TorNetworkTimeout => 0x06,
        ErrorKind::ForbiddenStreamTarget | ErrorKind::InvalidStreamTarget => 0x02,
        _ => 0x01,
    }
}

// ---------------------------------------------------------------------------------------
// HTTP proxy: CONNECT tunnels and plain absolute-form requests.
// ---------------------------------------------------------------------------------------

async fn http<S: AsyncRead + AsyncWrite + Unpin>(mut sock: S, first: u8, client: &Tor) -> std::io::Result<()> {
    let mut buf = vec![first];
    let header_end = loop {
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > MAX_HTTP_HEADER {
            sock.write_all(b"HTTP/1.1 431 Request Header Fields Too Large\r\n\r\n")
                .await?;
            return Err(std::io::Error::other("HTTP header too large"));
        }
        let mut chunk = [0u8; 2048];
        let n = sock.read(&mut chunk).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let body = buf[header_end..].to_vec();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let (method, target, version) = (
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts.next().unwrap_or("HTTP/1.1"),
    );

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = split_host_port(target, 443) else {
            sock.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await?;
            return Err(std::io::Error::other("bad CONNECT target"));
        };
        return match open(client, &host, port).await {
            Ok(mut stream) => {
                sock.write_all(b"HTTP/1.1 200 Connection Established\r\nProxy-Agent: Ondu\r\n\r\n")
                    .await?;
                if !body.is_empty() {
                    stream.write_all(&body).await?;
                }
                pipe(&mut sock, &mut stream).await
            }
            Err((_, msg)) => {
                sock.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                    .await?;
                Err(std::io::Error::other(msg))
            }
        };
    }

    // Absolute-form: GET http://host[:port]/path HTTP/1.1
    let Some(rest) = target.strip_prefix("http://") else {
        sock.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await?;
        return Err(std::io::Error::other(format!("unsupported HTTP proxy target {target}")));
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let Some((host, port)) = split_host_port(authority, 80) else {
        sock.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await?;
        return Err(std::io::Error::other("bad HTTP target"));
    };

    let mut out = format!("{method} {path} {version}\r\n");
    for line in lines.filter(|l| !l.is_empty()) {
        let name = line.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "proxy-connection" | "proxy-authorization" | "connection" | "keep-alive"
        ) {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    // One upstream host per client connection keeps the forwarding logic trivial.
    out.push_str("Connection: close\r\n\r\n");

    match open(client, &host, port).await {
        Ok(mut stream) => {
            stream.write_all(out.as_bytes()).await?;
            stream.write_all(&body).await?;
            stream.flush().await?;
            pipe(&mut sock, &mut stream).await
        }
        Err((_, msg)) => {
            sock.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                .await?;
            Err(std::io::Error::other(msg))
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Splits `host:port`, `[v6]:port` or a bare host (using `default_port`).
fn split_host_port(s: &str, default_port: u16) -> Option<(String, u16)> {
    if let Ok(addr) = s.parse::<SocketAddr>() {
        return Some((addr.ip().to_string(), addr.port()));
    }
    if let Some(v6) = s.strip_prefix('[') {
        let (host, rest) = v6.split_once(']')?;
        let port = match rest.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None => default_port,
        };
        return Some((host.to_string(), port));
    }
    match s.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => Some((h.to_string(), p.parse().ok()?)),
        Some(_) => None,
        None if !s.is_empty() => Some((s.to_string(), default_port)),
        None => None,
    }
}

async fn pipe<S: AsyncRead + AsyncWrite + Unpin>(sock: &mut S, stream: &mut Stream) -> std::io::Result<()> {
    stream.flush().await?;
    match copy_bidirectional(sock, stream).await {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::{is_local, split_host_port};

    #[test]
    fn local_destinations_skip_tor() {
        for h in ["localhost", "LOCALHOST.", "app.localhost", "127.0.0.1", "127.8.9.10", "::1", "[::1]", "10.0.0.5",
                  "172.16.4.1", "192.168.1.1", "169.254.1.1", "fd00::1", "fe80::1"] {
            assert!(is_local(h), "{h} should be local");
        }
        for h in ["example.com", "8.8.8.8", "2606:4700::1111", "172.32.0.1", "localhost.example.com", "x.onion"] {
            assert!(!is_local(h), "{h} should go through Tor");
        }
    }

    #[test]
    fn host_port_parsing() {
        assert_eq!(
            split_host_port("example.com:8080", 80),
            Some(("example.com".into(), 8080))
        );
        assert_eq!(split_host_port("example.com", 80), Some(("example.com".into(), 80)));
        assert_eq!(split_host_port("1.2.3.4:443", 80), Some(("1.2.3.4".into(), 443)));
        assert_eq!(split_host_port("[::1]:443", 80), Some(("::1".into(), 443)));
        assert_eq!(split_host_port("[::1]", 80), Some(("::1".into(), 80)));
        assert_eq!(split_host_port(":80", 80), None);
        assert_eq!(split_host_port("host:notaport", 80), None);
    }
}
