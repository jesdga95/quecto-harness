use crate::proxy::Proxies;
use crate::testing::{Reply, Seen, Server, read_request};
use crate::{Cause, Client, Options, Request};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

fn never() -> CancellationToken {
    CancellationToken::new()
}

async fn text(client: &Client, req: Request) -> String {
    let mut resp = client.send(&never(), &req).await.unwrap();
    let (body, stopped) = resp.body.read(&never(), 1 << 20).await;
    assert!(stopped.is_none());
    String::from_utf8(body).unwrap()
}

fn names(seen: &Seen) -> Vec<&str> {
    let mut names: Vec<&str> = seen.headers.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    names
}

#[tokio::test]
async fn sends_the_headers_go_sends_and_no_compression() {
    let server = Server::start(|_| Reply::new(200, "ok")).await;
    let client = Client::default();
    text(
        &client,
        Request::get(format!("{}/a?b=c%20d", server.url)).header("x-api-key", "k"),
    )
    .await;
    text(
        &client,
        Request::post(&server.url, "body").header("content-type", "text/plain"),
    )
    .await;
    text(&client, Request::post(&server.url, "")).await;
    let seen = server.seen();
    assert_eq!(names(&seen[0]), ["Host", "User-Agent", "X-Api-Key"]);
    assert_eq!(seen[0].target, "/a?b=c%20d");
    assert_eq!(seen[0].header("user-agent"), "Go-http-client/1.1");
    assert_eq!(
        names(&seen[1]),
        ["Content-Length", "Content-Type", "Host", "User-Agent"]
    );
    assert_eq!(
        (seen[1].target.as_str(), seen[1].text().as_str()),
        ("/", "body")
    );
    assert_eq!(seen[2].header("content-length"), "0");
}

#[tokio::test]
async fn follows_redirects() {
    let other = Server::start(|_| Reply::new(200, "other")).await;
    let to = other.url.replace("127.0.0.1", "localhost");
    let server = Server::start(
        move |r| match r.path().trim_start_matches('/').split_once('/') {
            Some((code, "away")) => Reply::new(code.parse().unwrap(), "").header("Location", &to),
            Some((code, _)) => Reply::new(code.parse().unwrap(), "").header("Location", "/end?x=1"),
            None if r.path() == "/loop" => Reply::new(302, "").header("Location", "/loop"),
            None if r.path() == "/none" => Reply::new(302, "stay"),
            None => Reply::new(200, "end"),
        },
    )
    .await;
    let client = Client::default();
    let post = |path: &str| {
        Request::post(format!("{}{path}", server.url), "body")
            .header("content-type", "text/plain")
            .header("authorization", "secret")
            .header("x-api-key", "k")
    };
    for (code, method, body) in [
        (301, "GET", ""),
        (302, "GET", ""),
        (303, "GET", ""),
        (307, "POST", "body"),
        (308, "POST", "body"),
    ] {
        assert_eq!(text(&client, post(&format!("/{code}/end"))).await, "end");
        let last = server.last();
        assert_eq!(
            (
                last.method.as_str(),
                last.text().as_str(),
                last.target.as_str()
            ),
            (method, body, "/end?x=1")
        );
        assert_eq!(last.header("referer"), format!("{}/{code}/end", server.url));
        assert_eq!(last.header("content-type").is_empty(), method == "GET");
        assert_eq!(last.header("authorization"), "secret");
    }
    assert_eq!(text(&client, post("/307/away")).await, "other");
    assert_eq!(
        other.last().header("authorization"),
        "",
        "credentials followed to another host"
    );
    assert_eq!(other.last().header("x-api-key"), "k");

    assert_eq!(text(&client, post("/none")).await, "stay");
    let before = server.seen().len();
    let e = client
        .send(&never(), &Request::get(format!("{}/loop", server.url)))
        .await
        .err()
        .unwrap();
    assert_eq!(e.to_string(), "Get \"/loop\": stopped after 10 redirects");
    assert_eq!(server.seen().len() - before, 10);
}

#[tokio::test]
async fn status_is_kept_as_written() {
    let server = Server::start(|_| {
        let mut r = Reply::new(200, "");
        "418 Short And Stout".clone_into(&mut r.status);
        r
    })
    .await;
    let resp = Client::default()
        .send(&never(), &Request::get(&server.url))
        .await
        .unwrap();
    assert_eq!(
        (resp.status, resp.status_line.as_str()),
        (418, "418 Short And Stout")
    );
}

#[tokio::test]
async fn connections_are_kept_until_closed() {
    let server = Server::start(|_| Reply::new(200, "ok")).await;
    let client = Client::default();
    let mut reused = Vec::new();
    for n in 0..4 {
        if n == 2 {
            client.close_idle();
        }
        let mut resp = client
            .send(&never(), &Request::get(&server.url))
            .await
            .unwrap();
        resp.body.read(&never(), 100).await;
        reused.push(resp.reused);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(reused, [false, true, false, true]);
}

#[tokio::test]
async fn errors_read_as_go_words_them() {
    let e = Client::default()
        .send(&never(), &Request::post("http://127.0.0.1:1/x", ""))
        .await
        .err()
        .unwrap();
    assert_eq!(
        e.to_string(),
        "Post \"http://127.0.0.1:1/x\": dial tcp 127.0.0.1:1: connect: connection refused"
    );
    assert_eq!(e.cause, Cause::Network);
    let e = Client::default()
        .send(&never(), &Request::get("ftp://a/"))
        .await
        .err()
        .unwrap();
    assert_eq!(
        e.to_string(),
        "Get \"ftp://a/\": unsupported protocol scheme \"ftp\""
    );
    let bad = Request::get("http://127.0.0.1:1/").header("x-api-key", "a\nb");
    let e = Client::default().send(&never(), &bad).await.err().unwrap();
    assert_eq!(
        e.to_string(),
        "Get \"http://127.0.0.1:1/\": net/http: invalid header field value for \"X-Api-Key\""
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move {
        for reply in ["", "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort"] {
            let mut conn = BufReader::new(listener.accept().await.unwrap().0);
            read_request(&mut conn).await.unwrap();
            conn.write_all(reply.as_bytes()).await.unwrap();
            conn.flush().await.unwrap();
        }
    });
    let e = Client::default()
        .send(&never(), &Request::get(&url))
        .await
        .err()
        .unwrap();
    assert_eq!(e.to_string(), format!("Get \"{url}\": EOF"));
    assert!(
        !e.closed_underneath(),
        "a new connection is not one closed while idle"
    );
    let mut resp = Client::default()
        .send(&never(), &Request::get(&url))
        .await
        .unwrap();
    let (body, e) = resp.body.read(&never(), 100).await;
    let e = e.unwrap();
    assert_eq!(
        (body.as_slice(), e.to_string().as_str()),
        (&b"short"[..], "unexpected EOF")
    );
    assert_eq!(e.cause, Cause::UnexpectedEof);
}

#[tokio::test]
async fn cancelling_closes_the_connection() {
    for headers in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let gone = tokio::spawn(async move {
            let mut conn = BufReader::new(listener.accept().await.unwrap().0);
            read_request(&mut conn).await.unwrap();
            if headers {
                conn.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
                conn.flush().await.unwrap();
            }
            conn.read(&mut [0; 1]).await.unwrap()
        });
        let cancel = never();
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            stop.cancel();
        });
        let started = Instant::now();
        let e = match Client::default().send(&cancel, &Request::get(&url)).await {
            Err(e) => e,
            Ok(mut resp) => resp.body.read(&cancel, 10).await.1.unwrap(),
        };
        assert_eq!(e.cause, Cause::Canceled);
        assert_eq!(gone.await.unwrap(), 0);
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}

#[tokio::test]
async fn headers_that_never_come_time_out() {
    let server = Server::start(|_| {
        std::thread::sleep(Duration::from_millis(400));
        Reply::new(200, "")
    })
    .await;
    let options = Options {
        header_timeout: Some(Duration::from_millis(100)),
        ..Options::default()
    };
    let late = Client::new(&options)
        .send(&never(), &Request::get(&server.url))
        .await;
    assert_eq!(late.err().unwrap().cause, Cause::HeaderTimeout);
}

fn through(proxy: &str) -> Client {
    let vars = |name: &str| {
        if name == "NO_PROXY" {
            String::new()
        } else {
            proxy.to_owned()
        }
    };
    Client::with_proxies(&Options::default(), Proxies::read(vars))
}

#[tokio::test]
async fn a_proxy_forwards_all_but_this_machine() {
    let proxy = Server::start(|_| Reply::new(200, "proxied")).await;
    let client = through(&proxy.url.replace("//", "//us%40er:pass@"));
    assert_eq!(
        text(&client, Request::get("http://far.invalid/a?b")).await,
        "proxied"
    );
    let seen = proxy.last();
    assert_eq!(
        (seen.target.as_str(), seen.header("host")),
        ("http://far.invalid/a?b", "far.invalid")
    );
    assert_eq!(seen.header("proxy-authorization"), "Basic dXNAZXI6cGFzcw==");

    let near = Server::start(|_| Reply::new(200, "direct")).await;
    assert_eq!(text(&client, Request::get(&near.url)).await, "direct");
    assert_eq!(
        text(
            &client,
            Request::get(near.url.replace("127.0.0.1", "localhost"))
        )
        .await,
        "direct"
    );
    assert_eq!(proxy.seen().len(), 1);
    assert_eq!(near.last().header("proxy-authorization"), "");
}

#[tokio::test]
async fn an_https_request_asks_the_proxy_for_a_tunnel() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let asked = tokio::spawn(async move {
        let mut conn = BufReader::new(listener.accept().await.unwrap().0);
        let seen = read_request(&mut conn).await.unwrap();
        conn.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        conn.flush().await.unwrap();
        let mut hello = [0; 1];
        conn.read_exact(&mut hello).await.unwrap();
        (seen, hello[0])
    });
    let client = through(&format!("user:pass@{at}"));
    let refused = client
        .send(&never(), &Request::get("https://far.invalid/a"))
        .await;
    assert!(refused.is_err());
    let (seen, hello) = asked.await.unwrap();
    assert_eq!(
        (seen.method.as_str(), seen.target.as_str()),
        ("CONNECT", "far.invalid:443")
    );
    assert_eq!(seen.header("proxy-authorization"), "Basic dXNlcjpwYXNz");
    assert_eq!(hello, 0x16, "a TLS handshake follows");
}
