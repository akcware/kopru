//! Local HTTP proxy (CONNECT). Connections to Discord get their ClientHello cut up so that DPI
//! cannot read the server name; everything else passes through untouched.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU8, Ordering};
use std::thread;
use std::time::Duration;

use crate::{dns, tls};

const DISCORD: [&str; 12] = [
    "discord.com",
    "discord.gg",
    "discordapp.com",
    "discordapp.net",
    "discord.media",
    "discord.co",
    "discord.dev",
    "discord.gift",
    "discord.new",
    "discordcdn.com",
    "discordstatus.com",
    "dis.gd",
];
pub const PORTS: std::ops::Range<u16> = 17817..17827;
pub const PAC_PATH: &str = "/proxy.pac";
const PING: &[u8] = b"GET /__kopru HTTP/1.1\r\n\r\n";
const PONG: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nkopru";
const MAX_HEAD: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Method {
    /// No change (bypass off).
    Off,
    /// Two TLS records, cut inside the server name, in separate TCP segments.
    RecordAndSegment,
    /// Two TLS records in one write.
    Record,
    /// The server name spread over many small records and segments.
    ManyRecords,
    /// Like the first, but the first segment dies on the way (TTL 1) and arrives last.
    Disorder,
}

impl Method {
    pub const ALL: [Method; 4] = [
        Method::RecordAndSegment,
        Method::Record,
        Method::ManyRecords,
        Method::Disorder,
    ];

    fn from_u8(v: u8) -> Method {
        Method::ALL
            .into_iter()
            .find(|m| *m as u8 == v)
            .unwrap_or(Method::Off)
    }
}

static METHOD: AtomicU8 = AtomicU8::new(Method::Off as u8);

pub fn set_method(m: Method) {
    METHOD.store(m as u8, Ordering::Relaxed);
}

pub fn method() -> Method {
    Method::from_u8(METHOD.load(Ordering::Relaxed))
}

pub fn is_discord(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    DISCORD.iter().any(|d| {
        host.strip_suffix(d)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    })
}

/// Proxy rules for the system: Discord's names come here, everything else goes direct. Should
/// Köprü be gone, Discord goes direct too.
fn pac(port: u16) -> String {
    let names = DISCORD.map(|d| format!("\"{d}\"")).join(",");
    format!(
        "function FindProxyForURL(url, host) {{\n\
         \x20 var d = [{names}];\n\
         \x20 host = host.toLowerCase();\n\
         \x20 for (var i = 0; i < d.length; i++)\n\
         \x20   if (host == d[i] || dnsDomainIs(host, \".\" + d[i]))\n\
         \x20     return \"PROXY 127.0.0.1:{port}; DIRECT\";\n\
         \x20 return \"DIRECT\";\n}}\n"
    )
}

/// Starts the proxy on this computer only and returns its port, or `None` when another
/// Köprü already runs.
pub fn start() -> io::Result<Option<u16>> {
    for port in PORTS {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            Ok(listener) => {
                thread::Builder::new()
                    .name("proxy".into())
                    .spawn(move || accept_loop(listener))?;
                return Ok(Some(port));
            }
            Err(_) if is_kopru(port) => return Ok(None),
            Err(_) => {}
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrInUse,
        "17817-17826 portlarının hepsi dolu",
    ))
}

fn is_kopru(port: u16) -> bool {
    let ask = || -> io::Result<bool> {
        let addr = (Ipv4Addr::LOCALHOST, port).into();
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(500))?;
        s.set_read_timeout(Some(Duration::from_millis(500)))?;
        s.write_all(PING)?;
        let mut answer = vec![0; PONG.len()];
        s.read_exact(&mut answer)?;
        Ok(answer == PONG)
    };
    ask().unwrap_or(false)
}

fn accept_loop(listener: TcpListener) {
    loop {
        match listener.accept() {
            Ok((client, _)) => {
                let _ = thread::Builder::new()
                    .name("conn".into())
                    .stack_size(512 * 1024)
                    .spawn(move || drop(serve(client)));
            }
            // e.g. out of file descriptors: do not spin.
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn serve(mut client: TcpStream) -> io::Result<()> {
    client.set_nodelay(true)?;
    client.set_read_timeout(Some(Duration::from_secs(15)))?;
    let (head, rest) = read_head(&mut client)?;
    if head.starts_with(b"GET /__kopru ") {
        return client.write_all(PONG);
    }
    if head.starts_with(format!("GET {PAC_PATH} ").as_bytes()) {
        let body = pac(client.local_addr()?.port());
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\n\
             Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            body.len()
        );
        return client.write_all((head + &body).as_bytes());
    }
    let Some(req) = Request::parse(&head) else {
        return client.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
    };

    let method = method();
    let bypass = method != Method::Off && is_discord(&req.host);
    let mut server = match connect(&req.host, req.port, bypass) {
        Ok(s) => s,
        Err(e) => {
            client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")?;
            return Err(e);
        }
    };
    server.set_nodelay(true)?;

    match req.forward {
        Some(head) => {
            server.write_all(&head)?;
            server.write_all(&rest)?;
        }
        None => {
            client.write_all(b"HTTP/1.1 200 OK\r\n\r\n")?;
            if bypass {
                let first = read_record(&mut client, rest)?;
                send_first(&mut server, &first, method)?;
            } else {
                server.write_all(&rest)?;
            }
        }
    }
    client.set_read_timeout(None)?;
    relay(client, server)
}

fn read_head(client: &mut TcpStream) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0; 2048];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(end + 4);
            return Ok((buf, rest));
        }
        if buf.len() > MAX_HEAD {
            return Err(io::ErrorKind::InvalidData.into());
        }
        match client.read(&mut chunk)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

struct Request {
    host: String,
    port: u16,
    /// For plain `GET http://…` requests: the head to send on. `None` for CONNECT.
    forward: Option<Vec<u8>>,
}

impl Request {
    /// The target always comes from the request line, never from the Host header: macOS clients
    /// leave the port out of the latter.
    fn parse(head: &[u8]) -> Option<Request> {
        let text = std::str::from_utf8(head).ok()?;
        let (line, headers) = text.split_once("\r\n")?;
        let mut words = line.split(' ');
        let (verb, target) = (words.next()?, words.next()?);
        if verb == "CONNECT" {
            let (host, port) = host_port(target, None)?;
            return Some(Request {
                host,
                port,
                forward: None,
            });
        }
        let url = target.strip_prefix("http://")?;
        let (authority, path) = match url.find('/') {
            Some(i) => url.split_at(i),
            None => (url, "/"),
        };
        let (host, port) = host_port(authority, Some(80))?;
        let mut forward = format!("{verb} {path} HTTP/1.1\r\nConnection: close\r\n");
        for h in headers.split("\r\n").filter(|h| !h.is_empty()) {
            let name = h.split(':').next()?.to_ascii_lowercase();
            if !matches!(name.as_str(), "connection" | "proxy-connection") {
                forward.push_str(h);
                forward.push_str("\r\n");
            }
        }
        forward.push_str("\r\n");
        Some(Request {
            host,
            port,
            forward: Some(forward.into_bytes()),
        })
    }
}

fn host_port(s: &str, default: Option<u16>) -> Option<(String, u16)> {
    let (host, port) = if let Some(v6) = s.strip_prefix('[') {
        let (host, rest) = v6.split_once(']')?;
        (host, rest.strip_prefix(':'))
    } else {
        match s.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (s, None),
        }
    };
    let port = match port {
        Some(p) => p.parse().ok()?,
        None => default?,
    };
    (!host.is_empty()).then(|| (host.to_owned(), port))
}

fn connect(host: &str, port: u16, secure_dns: bool) -> io::Result<TcpStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "adres bulunamadı");
    for addr in dns::resolve(host, port, secure_dns)?.iter().take(4) {
        match TcpStream::connect_timeout(addr, Duration::from_secs(5)) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Reads until the whole first TLS record is here: a ClientHello often spans several reads.
fn read_record(client: &mut TcpStream, mut buf: Vec<u8>) -> io::Result<Vec<u8>> {
    let mut chunk = [0; 4096];
    loop {
        let need = match buf.first() {
            Some(0x16) if buf.len() >= 5 => 5 + u16::from_be_bytes([buf[3], buf[4]]) as usize,
            Some(0x16) | None => 5,
            Some(_) => return Ok(buf), // not TLS
        };
        if buf.len() >= need {
            return Ok(buf);
        }
        match client.read(&mut chunk)? {
            0 => return Ok(buf),
            n => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

fn send_first(server: &mut TcpStream, first: &[u8], method: Method) -> io::Result<()> {
    let len = match first {
        [0x16, _, _, a, b, ..] => 5 + u16::from_be_bytes([*a, *b]) as usize,
        _ => return server.write_all(first),
    };
    let Some(record) = first.get(..len) else {
        return server.write_all(first);
    };
    let Some(sni) = tls::sni_range(record) else {
        return server.write_all(first);
    };
    let after = &first[len..];
    let inside = sni.start + 1;
    match method {
        Method::Off => server.write_all(record)?,
        Method::RecordAndSegment => {
            for piece in tls::split_record(record, &[inside]) {
                server.write_all(&piece)?;
            }
        }
        Method::Record => server.write_all(&tls::split_record(record, &[inside]).concat())?,
        Method::ManyRecords => {
            let cuts: Vec<_> = (inside..sni.end).step_by(3).collect();
            for piece in tls::split_record(record, &cuts) {
                server.write_all(&piece)?;
            }
        }
        Method::Disorder => {
            let pieces = tls::split_record(record, &[inside]);
            let ttl = server.ttl()?;
            server.set_ttl(1)?;
            let sent = server.write_all(&pieces[0]);
            thread::sleep(Duration::from_millis(10));
            server.set_ttl(ttl)?;
            sent?;
            for piece in &pieces[1..] {
                server.write_all(piece)?;
            }
        }
    }
    server.write_all(after)
}

fn relay(client: TcpStream, server: TcpStream) -> io::Result<()> {
    let (mut c2, mut s2) = (client.try_clone()?, server.try_clone()?);
    let up = thread::Builder::new()
        .name("up".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            let r = io::copy(&mut c2, &mut s2);
            // A clean end is passed on; after an error the other direction must stop too.
            let how = if r.is_ok() {
                Shutdown::Write
            } else {
                Shutdown::Both
            };
            let _ = s2.shutdown(how);
        })?;
    let (mut client, mut server) = (client, server);
    let _ = io::copy(&mut server, &mut client);
    let _ = client.shutdown(Shutdown::Both);
    let _ = server.shutdown(Shutdown::Both);
    let _ = up.join();
    Ok(())
}

/// Whether Discord's update server answers through the proxy. TLS is verified, so a block page
/// with another certificate does not count.
pub fn reaches_discord(port: u16) -> bool {
    let Ok(proxy) = ureq::Proxy::new(&format!("http://127.0.0.1:{port}")) else {
        return false;
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(Some(proxy))
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(6)))
        .build()
        .into();
    [
        "https://updates.discord.com/",
        "https://discord.com/api/v9/gateway",
    ]
    .iter()
    .all(|url| agent.get(*url).call().is_ok())
}

/// Tries each method on the real connection and keeps the first that works.
pub fn find_method(port: u16) -> Option<Method> {
    for m in Method::ALL {
        set_method(m);
        if reaches_discord(port) {
            return Some(m);
        }
    }
    set_method(Method::ALL[0]);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_discord_domains_match() {
        for yes in [
            "discord.com",
            "Updates.Discord.com",
            "x.y.discord.gg",
            "discord.com.",
        ] {
            assert!(is_discord(yes), "{yes}");
        }
        for no in ["notdiscord.com", "discord.com.evil.io", "example.com", ""] {
            assert!(!is_discord(no), "{no}");
        }
    }

    #[test]
    fn rules_cover_every_discord_domain() {
        let rules = pac(17820);
        assert!(DISCORD.iter().all(|d| rules.contains(&format!("\"{d}\""))));
        assert!(rules.contains("PROXY 127.0.0.1:17820; DIRECT"));
        assert_eq!(rules.matches('{').count(), rules.matches('}').count());
    }

    #[test]
    fn connect_target_comes_from_the_request_line() {
        let r = Request::parse(b"CONNECT discord.com:443 HTTP/1.1\r\nHost: discord.com\r\n\r\n");
        let r = r.unwrap();
        assert_eq!((r.host.as_str(), r.port), ("discord.com", 443));
        assert!(r.forward.is_none());
        let r = Request::parse(b"CONNECT [::1]:8443 HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!((r.host.as_str(), r.port), ("::1", 8443));
        assert!(Request::parse(b"CONNECT discord.com HTTP/1.1\r\n\r\n").is_none());
        assert!(Request::parse(b"GET / HTTP/1.1\r\n\r\n").is_none());
    }

    #[test]
    fn plain_http_is_rewritten() {
        let r = Request::parse(
            b"GET http://a.io/x?y=1 HTTP/1.1\r\nHost: a.io\r\nProxy-Connection: keep-alive\r\n\r\n",
        )
        .unwrap();
        assert_eq!((r.host.as_str(), r.port), ("a.io", 80));
        let head = String::from_utf8(r.forward.unwrap()).unwrap();
        assert_eq!(
            head,
            "GET /x?y=1 HTTP/1.1\r\nConnection: close\r\nHost: a.io\r\n\r\n"
        );
    }

    /// Every method must deliver the same handshake bytes to the server.
    #[test]
    fn methods_keep_the_handshake_intact() {
        let mut hello = tls::tests::hello("gateway.discord.gg");
        let handshake = hello[5..].to_vec();
        hello.extend_from_slice(b"early");
        for m in [
            Method::RecordAndSegment,
            Method::Record,
            Method::ManyRecords,
        ] {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut out = TcpStream::connect(l.local_addr().unwrap()).unwrap();
            let (mut peer, _) = l.accept().unwrap();
            send_first(&mut out, &hello, m).unwrap();
            drop(out);
            let mut got = Vec::new();
            peer.read_to_end(&mut got).unwrap();
            let (mut p, mut joined, mut records) = (0, Vec::new(), 0);
            while got.len() - p > 5 {
                let n = u16::from_be_bytes([got[p + 3], got[p + 4]]) as usize;
                joined.extend_from_slice(&got[p + 5..p + 5 + n]);
                p += 5 + n;
                records += 1;
            }
            assert_eq!(joined, handshake, "{m:?}");
            assert_eq!(&got[p..], b"early", "{m:?}");
            assert!(records >= 2, "{m:?}");
        }
    }
}
