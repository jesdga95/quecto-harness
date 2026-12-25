//! A scripted HTTP server for tests. It records each request as it arrived
//! and writes back what a closure answers.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// One request, with its headers in the case they came in.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Seen {
    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or_default()
    }

    /// A query value as it was escaped, or empty.
    pub fn query(&self, name: &str) -> &str {
        let (_, query) = self.target.split_once('?').unwrap_or_default();
        let mut pairs = query.split('&').filter_map(|p| p.split_once('='));
        pairs.find(|(n, _)| *n == name).map_or("", |(_, v)| v)
    }

    pub fn header(&self, name: &str) -> &str {
        let mut all = self.headers.iter();
        all.find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map_or("", |(_, v)| v)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The method, target and headers, without the ones every request has.
    pub fn line(&self) -> String {
        let common = [
            "host",
            "content-length",
            "accept-encoding",
            "user-agent",
            "connection",
        ];
        let shown = self
            .headers
            .iter()
            .filter(|(n, _)| !common.contains(&n.to_ascii_lowercase().as_str()));
        let mut shown: Vec<String> = shown.map(|(n, v)| format!("{n}: {v}")).collect();
        shown.sort();
        format!("{} {} [{}]", self.method, self.target, shown.join("; "))
    }
}

pub enum Part {
    Data(Vec<u8>),
    Wait(Duration),
}

/// An answer. One piece of data is sent with its length, several in chunks.
pub struct Reply {
    pub status: String,
    pub headers: Vec<(String, String)>,
    pub parts: Vec<Part>,
}

impl Reply {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Reply {
            status: status.to_string(),
            headers: Vec::new(),
            parts: vec![Part::Data(body.into())],
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Text sent as an event stream, one frame at a time.
    pub fn frames(frames: &[&str]) -> Self {
        let parts = frames
            .iter()
            .map(|f| Part::Data(format!("{f}\n\n").into_bytes()));
        Reply {
            status: "200".to_owned(),
            headers: vec![("Content-Type".to_owned(), "text/event-stream".to_owned())],
            parts: parts.collect(),
        }
    }

    pub fn wait(mut self, time: Duration) -> Self {
        self.parts.push(Part::Wait(time));
        self
    }

    pub fn data(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.parts.push(Part::Data(body.into()));
        self
    }
}

pub struct Server {
    pub url: String,
    pub addr: SocketAddr,
    seen: Arc<Mutex<Vec<Seen>>>,
    task: JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    pub async fn start(answer: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let addr = listener.local_addr().expect("a bound address");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let answer = Arc::new(answer);
        let log = seen.clone();
        let task = tokio::spawn(async move {
            while let Ok((conn, _)) = listener.accept().await {
                tokio::spawn(serve(conn, answer.clone(), log.clone()));
            }
        });
        Server {
            url: format!("http://{addr}"),
            addr,
            seen,
            task,
        }
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn last(&self) -> Seen {
        self.seen().pop().unwrap_or_default()
    }
}

/// Reads one request, or None when the connection has ended.
pub async fn read_request(conn: &mut BufReader<TcpStream>) -> Option<Seen> {
    let mut line = String::new();
    conn.read_line(&mut line).await.ok().filter(|n| *n > 0)?;
    let mut words = line.split_whitespace();
    let mut seen = Seen {
        method: words.next()?.to_owned(),
        target: words.next()?.to_owned(),
        ..Seen::default()
    };
    loop {
        line.clear();
        conn.read_line(&mut line).await.ok().filter(|n| *n > 0)?;
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        seen.headers
            .push((name.to_owned(), value.trim().to_owned()));
    }
    let length = seen.header("content-length").parse().unwrap_or(0);
    seen.body = vec![0; length];
    conn.read_exact(&mut seen.body).await.ok()?;
    Some(seen)
}

async fn serve(conn: TcpStream, answer: Arc<impl Fn(&Seen) -> Reply>, log: Arc<Mutex<Vec<Seen>>>) {
    let _ = conn.set_nodelay(true);
    let mut conn = BufReader::new(conn);
    while let Some(req) = read_request(&mut conn).await {
        let reply = answer(&req);
        log.lock().unwrap_or_else(PoisonError::into_inner).push(req);
        if write(&mut conn, reply).await.is_err() {
            return;
        }
    }
}

async fn write(conn: &mut BufReader<TcpStream>, reply: Reply) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {}\r\n", reply.status);
    if !reply.status.contains(' ') {
        head = format!("HTTP/1.1 {} \r\n", reply.status);
    }
    for (name, value) in &reply.headers {
        head += &format!("{name}: {value}\r\n");
    }
    if let [Part::Data(body)] = reply.parts.as_slice() {
        if !reply.status.starts_with("304") {
            head += &format!("Content-Length: {}\r\n", body.len());
        }
        conn.write_all(format!("{head}\r\n").as_bytes()).await?;
        if !reply.status.starts_with("304") {
            conn.write_all(body).await?;
        }
        return conn.flush().await;
    }
    conn.write_all(format!("{head}Transfer-Encoding: chunked\r\n\r\n").as_bytes())
        .await?;
    conn.flush().await?;
    for part in reply.parts {
        match part {
            Part::Wait(time) => tokio::time::sleep(time).await,
            Part::Data(data) if data.is_empty() => {}
            Part::Data(data) => {
                conn.write_all(format!("{:x}\r\n", data.len()).as_bytes())
                    .await?;
                conn.write_all(&data).await?;
                conn.write_all(b"\r\n").await?;
                conn.flush().await?;
            }
        }
    }
    conn.write_all(b"0\r\n\r\n").await?;
    conn.flush().await
}
