//! DNS over HTTPS for the blocked names: providers answer them with a block page's address.
//! The resolvers are reached by IP, so no lookup is needed to get started.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const RESOLVERS: [&str; 3] = [
    "https://1.1.1.1/dns-query",
    "https://8.8.8.8/resolve",
    "https://1.0.0.1/dns-query",
];
const TTL: Duration = Duration::from_secs(300);

type Cache = HashMap<String, (Instant, Vec<Ipv4Addr>)>;
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);
static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .proxy(None) // never loop through ourselves via HTTPS_PROXY
        .timeout_global(Some(Duration::from_secs(4)))
        .build()
        .into()
});

pub fn resolve(host: &str, port: u16, secure: bool) -> std::io::Result<Vec<SocketAddr>> {
    if secure
        && host.parse::<IpAddr>().is_err()
        && let Some(ips) = doh(host)
    {
        return Ok(ips.into_iter().map(|ip| (ip, port).into()).collect());
    }
    Ok((host, port).to_socket_addrs()?.collect())
}

fn doh(host: &str) -> Option<Vec<Ipv4Addr>> {
    if let Some((at, ips)) = CACHE.lock().unwrap().get(host)
        && at.elapsed() < TTL
    {
        return Some(ips.clone());
    }
    let ips = RESOLVERS.iter().find_map(|url| {
        let body = AGENT
            .get(format!("{url}?name={host}&type=A"))
            .header("accept", "application/dns-json")
            .call()
            .ok()?
            .body_mut()
            .read_to_string()
            .ok()?;
        Some(addresses(&body)).filter(|v| !v.is_empty())
    })?;
    CACHE
        .lock()
        .unwrap()
        .insert(host.to_owned(), (Instant::now(), ips.clone()));
    Some(ips)
}

/// The IPv4 `"data"` values of a DNS JSON answer (CNAMEs are skipped).
fn addresses(json: &str) -> Vec<Ipv4Addr> {
    json.split("\"data\"")
        .skip(1)
        .filter_map(|s| s.split('"').nth(1)?.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_addresses_and_skips_names() {
        let json = r#"{"Status":0,"Question":[{"name":"a","type":1}],"Answer":[
            {"name":"a","type":5,"TTL":60,"data":"b.example."},
            {"name":"b","type":1,"TTL":60,"data": "162.159.128.233"},
            {"name":"b","type":1,"TTL":60,"data":"162.159.135.232"}]}"#;
        let ips = super::addresses(json);
        assert_eq!(ips.len(), 2);
        assert_eq!(ips[0].to_string(), "162.159.128.233");
        assert!(super::addresses(r#"{"Status":3}"#).is_empty());
    }
}
