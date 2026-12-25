use std::net::IpAddr;
use url::Url;

/// The proxies the environment names, and the hosts that skip them.
#[derive(Debug, Default)]
pub struct Proxies {
    http: Option<Url>,
    https: Option<Url>,
    skip: Vec<Skip>,
}

#[derive(Debug)]
enum Skip {
    All,
    Network(IpAddr, u8),
    Address(IpAddr, String),
    Domain {
        suffix: String,
        port: String,
        itself: bool,
    },
}

impl Proxies {
    pub fn from_env() -> Self {
        let mut p = Self::read(|name| std::env::var(name).unwrap_or_default());
        // A CGI server turns a request's Proxy header into this variable.
        if std::env::var_os("REQUEST_METHOD").is_some_and(|v| !v.is_empty()) {
            p.http = None;
        }
        p
    }

    pub(crate) fn read(var: impl Fn(&str) -> String) -> Self {
        let any = |name: &str| {
            let upper = var(name);
            if upper.is_empty() {
                var(&name.to_ascii_lowercase())
            } else {
                upper
            }
        };
        Proxies {
            http: address(&any("HTTP_PROXY")),
            https: address(&any("HTTPS_PROXY")),
            skip: skips(&any("NO_PROXY")),
        }
    }

    /// The proxy for one address. This machine is always reached directly.
    pub fn choose(&self, https: bool, host: &str, port: u16) -> Option<&Url> {
        let proxy = if https { &self.https } else { &self.http }.as_ref()?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let ip = host.parse::<IpAddr>().ok().map(|ip| ip.to_canonical());
        if host == "localhost" || ip.is_some_and(|ip| ip.is_loopback()) {
            return None;
        }
        let host = host.trim().to_lowercase();
        let port = port.to_string();
        let skipped = self.skip.iter().any(|s| match s {
            Skip::All => true,
            Skip::Network(net, bits) => ip.is_some_and(|ip| within(ip, *net, *bits)),
            Skip::Address(a, p) => ip == Some(*a) && (p.is_empty() || *p == port),
            Skip::Domain {
                suffix,
                port: p,
                itself,
            } => {
                (host.ends_with(suffix) || (*itself && host == suffix[1..]))
                    && (p.is_empty() || *p == port)
            }
        });
        (!skipped).then_some(proxy)
    }
}

fn address(text: &str) -> Option<Url> {
    if text.is_empty() {
        return None;
    }
    let usable = |u: &Url| u.has_host();
    let url = Url::parse(text)
        .ok()
        .filter(usable)
        .or_else(|| Url::parse(&format!("http://{text}")).ok().filter(usable))?;
    matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h").then_some(url)
}

fn skips(list: &str) -> Vec<Skip> {
    let mut out = Vec::new();
    for entry in list.split(',') {
        let entry = entry.trim().to_lowercase();
        if entry.is_empty() {
            continue;
        }
        if entry == "*" {
            return vec![Skip::All];
        }
        if let Some((net, bits)) = network(&entry) {
            out.push(Skip::Network(net, bits));
            continue;
        }
        let (host, port) = match split_port(&entry) {
            Some((host, port)) => (host, port),
            None => (entry.as_str(), ""),
        };
        if host.is_empty() {
            continue;
        }
        if let Ok(ip) = host.parse::<IpAddr>() {
            out.push(Skip::Address(ip.to_canonical(), port.to_owned()));
            continue;
        }
        let host = host
            .strip_prefix('*')
            .filter(|h| h.starts_with('.'))
            .unwrap_or(host);
        let itself = !host.starts_with('.');
        out.push(Skip::Domain {
            suffix: if itself {
                format!(".{host}")
            } else {
                host.to_owned()
            },
            port: port.to_owned(),
            itself,
        });
    }
    out
}

fn split_port(entry: &str) -> Option<(&str, &str)> {
    let (host, port) = entry.rsplit_once(':')?;
    match host.strip_prefix('[') {
        Some(host) => Some((host.strip_suffix(']')?, port)),
        None if host.contains(':') => None,
        None => Some((host, port)),
    }
}

fn network(entry: &str) -> Option<(IpAddr, u8)> {
    let (ip, bits) = entry.split_once('/')?;
    let ip: IpAddr = ip.parse().ok()?;
    let bits: u8 = bits.parse().ok()?;
    (bits <= if ip.is_ipv4() { 32 } else { 128 }).then_some((ip, bits))
}

fn within(ip: IpAddr, net: IpAddr, bits: u8) -> bool {
    let shift = |width: u8| u32::from(width - bits);
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            (a.to_bits() ^ b.to_bits())
                .checked_shr(shift(32))
                .unwrap_or(0)
                == 0
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            (a.to_bits() ^ b.to_bits())
                .checked_shr(shift(128))
                .unwrap_or(0)
                == 0
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(no_proxy: &str) -> Proxies {
        Proxies::read(|name| match name {
            "HTTP_PROXY" => "proxy.test:3128".into(),
            "https_proxy" => "https://user:pw@secure.test".into(),
            "NO_PROXY" => no_proxy.into(),
            _ => String::new(),
        })
    }

    #[test]
    fn this_machine_is_never_proxied() {
        let p = with("");
        for host in [
            "localhost",
            "127.0.0.1",
            "127.9.9.9",
            "[::1]",
            "::ffff:127.0.0.1",
        ] {
            assert!(p.choose(false, host, 80).is_none(), "{host}");
        }
        assert_eq!(
            p.choose(false, "a.test", 80).unwrap().as_str(),
            "http://proxy.test:3128/"
        );
        assert_eq!(
            p.choose(true, "a.test", 443).unwrap().host_str(),
            Some("secure.test")
        );
        assert!(
            Proxies::read(|_| String::new())
                .choose(false, "a.test", 80)
                .is_none()
        );
    }

    #[test]
    fn no_proxy_is_read_as_go_reads_it() {
        for (list, host, port, direct) in [
            ("*", "a.test", 80, true),
            ("a.test", "a.test", 80, true),
            ("a.test", "b.a.test", 80, true),
            ("a.test", "ba.test", 80, false),
            (".a.test", "a.test", 80, false),
            ("*.a.test", "b.a.test", 80, true),
            ("*.a.test", "a.test", 80, false),
            ("x, A.test:8080", "a.test", 8080, true),
            ("a.test:8080", "a.test", 80, false),
            ("10.0.0.0/8", "10.1.2.3", 80, true),
            ("10.0.0.0/8", "11.1.2.3", 80, false),
            ("0.0.0.0/0", "11.1.2.3", 80, true),
            ("192.168.1.2", "192.168.1.2", 80, true),
            ("192.168.1.2:81", "192.168.1.2", 80, false),
            ("[fd00::1]:80", "[fd00::1]", 80, true),
            ("fd00::/8", "fd12::1", 80, true),
            (":80", "a.test", 80, false),
        ] {
            assert_eq!(
                with(list).choose(false, host, port).is_none(),
                direct,
                "{list} {host}:{port}"
            );
        }
    }
}
