//! What counts as an address to listen on or to reach.

/// Whether text is a host and a port from 1 to 65535.
pub(crate) fn valid_listen(s: &str) -> bool {
    let Some((host, port)) = s.rsplit_once(':') else {
        return false;
    };
    let host = match host.strip_prefix('[') {
        // Only the address inside the brackets may hold a colon.
        Some(rest) => match rest.strip_suffix(']') {
            Some(inner) if !inner.contains(']') => inner,
            _ => return false,
        },
        None if host.contains([':', ']']) => return false,
        None => host,
    };
    !host.contains('[')
        && !port.contains(['[', ']'])
        && port.parse::<i64>().is_ok_and(|n| (1..=65535).contains(&n))
}

/// The address without its trailing slashes, when it is an http or https URL
/// with a host.
pub fn valid_address(s: &str) -> Option<String> {
    is_url(s).then(|| s.trim_end_matches('/').to_owned())
}

fn is_url(s: &str) -> bool {
    if s.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    let (s, fragment) = s.split_once('#').unwrap_or((s, ""));
    let Some((scheme, rest)) = s.split_once(':') else {
        return false;
    };
    if !["http", "https"]
        .iter()
        .any(|v| scheme.eq_ignore_ascii_case(v))
    {
        return false;
    }
    let rest = rest.split_once('?').map_or(rest, |(r, _)| r);
    let Some(rest) = rest.strip_prefix("//") else {
        return false;
    };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (user, host) = match authority.rsplit_once('@') {
        Some((user, host)) => (user, host),
        None => ("", authority),
    };
    !host.is_empty()
        && valid_user(user)
        && valid_host(host)
        && valid_escapes(user)
        && valid_escapes(path)
        && valid_escapes(fragment)
}

fn valid_escapes(s: &str) -> bool {
    s.split('%').skip(1).all(|rest| {
        rest.as_bytes()
            .get(..2)
            .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit))
    })
}

fn valid_user(s: &str) -> bool {
    s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-._:~!$&'()*+,;=%@".contains(c))
}

fn valid_host(host: &str) -> bool {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if let Some(rest) = host.strip_prefix('[') {
        let Some((inner, port)) = rest.rsplit_once(']') else {
            return false;
        };
        let port_ok = port.is_empty() || port.strip_prefix(':').is_some_and(digits);
        // A zone follows the address after an escaped percent sign.
        let (addr, zone) = inner.split_once("%25").unwrap_or((inner, "x"));
        return port_ok && !zone.is_empty() && addr.parse::<std::net::Ipv6Addr>().is_ok();
    }
    let (name, port) = host.split_once(':').unwrap_or((host, ""));
    let allowed =
        |c: char| !c.is_ascii() || c.is_ascii_alphanumeric() || "-_.~!$&'()*+,;=<>\"".contains(c);
    digits(port) && name.chars().all(|c| allowed(c) || c == '%') && host_escapes(name)
}

/// A host may escape only the bytes of characters that are not ASCII.
fn host_escapes(name: &str) -> bool {
    valid_escapes(name) && name.split('%').skip(1).all(|r| r.as_bytes()[0] >= b'8')
}
