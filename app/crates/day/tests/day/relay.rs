//! A relay between the app and the server, so a test can hold one request
//! back, or lose the answer to one the server has already taken.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum When {
    /// Before the server sees the request.
    Before,
    /// After the server answered. The app never gets the answer.
    After,
}

struct Rule {
    method: String,
    /// The end of the path.
    end: String,
    when: When,
    stop: Stop,
}

/// The request a rule stops at, once it comes.
#[derive(Clone, Default)]
pub struct Stop {
    caught: Arc<AtomicBool>,
    released: Arc<AtomicBool>,
}

impl Stop {
    pub fn caught(&self) -> bool {
        self.caught.load(Ordering::SeqCst)
    }

    pub fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
    }

    fn wait(&self) {
        self.caught.store(true, Ordering::SeqCst);
        while !self.released.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(3));
        }
    }
}

#[derive(Clone)]
pub struct Relay {
    pub address: String,
    rules: Arc<Mutex<Vec<Rule>>>,
}

impl Relay {
    pub fn start(server: String) -> Relay {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let relay = Relay {
            address: listener.local_addr().expect("an address").to_string(),
            rules: Arc::default(),
        };
        let serving = relay.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (relay, server) = (serving.clone(), server.clone());
                std::thread::spawn(move || {
                    let _ = relay.pass(stream, &server);
                });
            }
        });
        relay
    }

    fn rule(&self, method: &str, end: &str, when: When) -> Stop {
        let stop = Stop::default();
        self.rules.lock().unwrap().push(Rule {
            method: method.into(),
            end: end.into(),
            when,
            stop: stop.clone(),
        });
        stop
    }

    /// Keeps the next such request from the server until it is released.
    pub fn hold(&self, method: &str, end: &str) -> Stop {
        self.rule(method, end, When::Before)
    }

    /// Lets the server take the next such request and loses its answer.
    pub fn lose(&self, method: &str, end: &str) -> Stop {
        self.rule(method, end, When::After)
    }

    /// One request a connection, which keeps every answer's end plain.
    fn pass(&self, mut app: TcpStream, server: &str) -> std::io::Result<()> {
        let mut reader = BufReader::new(app.try_clone()?);
        let mut first = String::new();
        if reader.read_line(&mut first)? == 0 {
            return Ok(());
        }
        let mut head = first.clone();
        let mut length = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                break;
            }
            let (name, value) = line.split_once(':').unwrap_or_default();
            match name.to_ascii_lowercase().as_str() {
                "host" => head += &format!("Host: {server}\r\n"),
                "connection" => {}
                "content-length" => {
                    length = value.trim().parse().unwrap_or(0);
                    head += &line;
                }
                _ => head += &line,
            }
        }
        head += "Connection: close\r\n\r\n";
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;

        let mut words = first.split_whitespace();
        let method = words.next().unwrap_or_default();
        let path = words.next().unwrap_or_default();
        let path = path.split('?').next().unwrap_or_default();
        let rule = {
            let mut rules = self.rules.lock().unwrap();
            let at = rules
                .iter()
                .position(|r| r.method == method && path.ends_with(&r.end));
            at.map(|at| rules.remove(at))
        };
        if let Some(rule) = rule.as_ref().filter(|r| r.when == When::Before) {
            rule.stop.wait();
        }
        let mut upstream = TcpStream::connect(server)?;
        upstream.write_all(head.as_bytes())?;
        upstream.write_all(&body)?;
        if let Some(rule) = rule.filter(|r| r.when == When::After) {
            let mut answer = Vec::new();
            upstream.read_to_end(&mut answer)?;
            rule.stop.wait();
            return Ok(());
        }
        let mut piece = [0; 16384];
        loop {
            let n = upstream.read(&mut piece)?;
            if n == 0 {
                return Ok(());
            }
            app.write_all(&piece[..n])?;
        }
    }
}
