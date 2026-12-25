//! Who may reach a handler: the Host, Origin and fetch-site checks, and the
//! session token.

use crate::reply::{self, Reply};
use crate::request::Req;
use hyper::header::{self, HeaderName};
use hyper::{Method, StatusCode};
use std::net::IpAddr;

pub const COOKIE: &str = "qh";
const COOKIE_AGE: u32 = 30 * 24 * 60 * 60;

/// The host of "host:port", or None when there is no port.
pub fn split_host(hostport: &str) -> Option<(&str, &str)> {
    let (host, port) = hostport.rsplit_once(':')?;
    if let Some(inner) = host.strip_prefix('[') {
        return Some((inner.strip_suffix(']')?, port));
    }
    (!host.contains([':', '[', ']'])).then_some((host, port))
}

/// An IP address, localhost, or the host listened on. A page that rebinds its
/// own domain to this machine is still named by the Host header.
fn host_allowed(listen: &str, hostport: &str) -> bool {
    let host = split_host(hostport).map_or(hostport, |(h, _)| h);
    let host = host.trim_matches(['[', ']']);
    host.is_empty()
        || host.parse::<IpAddr>().is_ok()
        || host.eq_ignore_ascii_case("localhost")
        || split_host(listen).is_some_and(|(l, _)| host.eq_ignore_ascii_case(l))
}

fn origin_allowed(listen: &str, origin: &str) -> bool {
    let Some((_, port)) = split_host(listen) else {
        return false;
    };
    origin == format!("http://localhost:{port}")
        || origin == format!("http://127.0.0.1:{port}")
        || origin == format!("http://{listen}")
}

/// Refuses a cross-site request outright.
pub fn cross_site(listen: &str, req: &Req) -> Option<Reply> {
    const CROSS: &str = "Cross-site requests are refused: open the URL printed by quecto-harness";
    let refuse = |status, message| Some(reply::error(status, message));
    if req.method == Method::OPTIONS && req.path.starts_with("/api/") {
        return refuse(
            StatusCode::METHOD_NOT_ALLOWED,
            "OPTIONS is not accepted here",
        );
    }
    if !host_allowed(listen, req.host()) {
        return refuse(
            StatusCode::FORBIDDEN,
            "The Host header names another server: open the URL printed by quecto-harness",
        );
    }
    if req.header(HeaderName::from_static("sec-fetch-site")) == "cross-site" {
        return refuse(StatusCode::FORBIDDEN, CROSS);
    }
    let origin = req.origin();
    let allowed = std::str::from_utf8(origin).is_ok_and(|o| origin_allowed(listen, o));
    if !origin.is_empty() && !allowed {
        return refuse(StatusCode::FORBIDDEN, CROSS);
    }
    None
}

/// Whether two secrets are equal, in time that depends on their length only.
fn same(a: &str, b: &str) -> bool {
    let differs = a
        .bytes()
        .zip(b.bytes())
        .fold(0, |acc, (x, y)| acc | (x ^ y));
    a.len() == b.len() && std::hint::black_box(differs) == 0
}

pub fn authorised(token: &str, req: &Req) -> bool {
    if req.cookie(COOKIE).is_some_and(|c| same(c, token)) {
        return true;
    }
    let header = req.header(header::AUTHORIZATION);
    if header
        .strip_prefix("Bearer ")
        .is_some_and(|t| same(t, token))
    {
        return true;
    }
    let query = req.query("token");
    !query.is_empty() && same(&query, token)
}

/// Turns the token in the URL into a cookie, so it leaves the address bar.
pub fn sign_in(token: &str, req: &Req) -> Option<Reply> {
    let query = req.query("token");
    if query.is_empty() || !same(&query, token) {
        return None;
    }
    let body = if req.method == Method::GET {
        "<a href=\"/\">See Other</a>.\n\n"
    } else {
        ""
    };
    let mut out = reply::respond(StatusCode::SEE_OTHER, body);
    reply::set(&mut out, header::LOCATION, "/");
    if req.method == Method::GET || req.method == Method::HEAD {
        reply::set(&mut out, header::CONTENT_TYPE, "text/html; charset=utf-8");
    }
    let cookie =
        format!("{COOKIE}={token}; Path=/; Max-Age={COOKIE_AGE}; HttpOnly; SameSite=Strict");
    reply::set(&mut out, header::SET_COOKIE, &cookie);
    Some(out)
}
