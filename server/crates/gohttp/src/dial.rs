use crate::client::Options;
use crate::proxy::Proxies;
use base64::Engine as _;
use hyper::Uri;
use hyper::header::HeaderValue;
use hyper::rt::{Read, ReadBufCursor, Write};
use hyper_util::client::legacy::connect::proxy::{SocksV5, Tunnel};
use hyper_util::client::legacy::connect::{Connected, Connection, HttpConnector};
use hyper_util::rt::TokioIo;
use std::io;
use std::pin::Pin;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, LazyLock};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, crypto::aws_lc_rs};
use tower_service::Service;
use url::Url;

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type Dialing<T> = Pin<Box<dyn Future<Output = Result<T, BoxError>> + Send>>;

trait Socket: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Socket for T {}
type Stream = TokioIo<Box<dyn Socket>>;

/// How many requests one connection has carried.
#[derive(Clone, Default)]
pub struct Uses(pub Arc<AtomicUsize>);

/// An open connection, to the server or to a proxy that forwards requests.
pub struct Conn {
    io: Stream,
    forwarded: bool,
    uses: Uses,
}

impl Connection for Conn {
    fn connected(&self) -> Connected {
        Connected::new()
            .proxy(self.forwarded)
            .extra(self.uses.clone())
    }
}

impl Read for Conn {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl Write for Conn {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// Opens a connection and, for https, secures it.
#[derive(Clone)]
struct Direct {
    tcp: HttpConnector,
    tls: Arc<ClientConfig>,
    tls_timeout: Option<Duration>,
}

impl Direct {
    async fn secure(&self, io: Box<dyn Socket>, host: &str) -> Result<Stream, BoxError> {
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let name = ServerName::try_from(host)?;
        let shake = TlsConnector::from(self.tls.clone()).connect(name, io);
        let io = match self.tls_timeout {
            Some(limit) => tokio::time::timeout(limit, shake)
                .await
                .map_err(|_| "net/http: TLS handshake timeout")??,
            None => shake.await?,
        };
        Ok(TokioIo::new(Box::new(io)))
    }
}

impl Service<Uri> for Direct {
    type Response = Stream;
    type Error = BoxError;
    type Future = Dialing<Stream>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, to: Uri) -> Self::Future {
        let mut this = self.clone();
        Box::pin(async move {
            let host = to.host().unwrap_or_default().to_owned();
            let https = to.scheme_str() == Some("https");
            let io: Box<dyn Socket> = Box::new(this.tcp.call(to).await?.into_inner());
            if https {
                return this.secure(io, &host).await;
            }
            Ok(TokioIo::new(io))
        })
    }
}

/// Opens connections, through a proxy where the environment names one.
#[derive(Clone)]
pub struct Dialer {
    direct: Direct,
    proxies: Arc<Proxies>,
}

impl Dialer {
    pub fn new(options: &Options, proxies: Arc<Proxies>) -> Self {
        let mut tcp = HttpConnector::new();
        tcp.enforce_http(false);
        tcp.set_nodelay(true);
        tcp.set_keepalive(Some(Duration::from_secs(15)));
        tcp.set_keepalive_interval(Some(Duration::from_secs(15)));
        tcp.set_keepalive_retries(Some(9));
        tcp.set_connect_timeout(options.connect_timeout);
        Dialer {
            direct: Direct {
                tcp,
                tls: tls(),
                tls_timeout: options.tls_timeout,
            },
            proxies,
        }
    }

    /// The authorization a forwarding proxy asks for on each request.
    pub fn proxy_authorization(&self, url: &Url) -> Option<String> {
        if url.scheme() != "http" {
            return None;
        }
        let port = url.port_or_known_default()?;
        let proxy = self.proxies.choose(false, url.host_str()?, port)?;
        if proxy.scheme().starts_with("socks") {
            return None;
        }
        authorization(proxy)
    }
}

/// The system's own certificate checks. A system that offers none refuses
/// every https server. The certificates are read once, since that takes time.
fn tls() -> Arc<ClientConfig> {
    static TLS: LazyLock<Arc<ClientConfig>> = LazyLock::new(load_tls);
    TLS.clone()
}

fn load_tls() -> Arc<ClientConfig> {
    use rustls_platform_verifier::BuilderVerifierExt;
    use tokio_rustls::rustls::RootCertStore;
    let builder = || {
        ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("aws-lc-rs supports the default TLS versions")
    };
    let config = match builder().with_platform_verifier() {
        Ok(b) => b.with_no_client_auth(),
        Err(_) => builder()
            .with_root_certificates(RootCertStore::empty())
            .with_no_client_auth(),
    };
    Arc::new(config)
}

impl Service<Uri> for Dialer {
    type Response = Conn;
    type Error = BoxError;
    type Future = Dialing<Conn>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, to: Uri) -> Self::Future {
        let mut direct = self.direct.clone();
        let https = to.scheme_str() == Some("https");
        let host = to.host().unwrap_or_default().to_owned();
        let port = to.port_u16().unwrap_or(if https { 443 } else { 80 });
        let proxy = self.proxies.choose(https, &host, port).cloned();
        Box::pin(async move {
            let Some(proxy) = proxy else {
                return Ok(Conn::new(direct.call(to).await?, false));
            };
            let at = proxy_uri(&proxy)?;
            let io = if proxy.scheme().starts_with("socks") {
                let mut via = SocksV5::new(at, direct.clone());
                if let Some((user, password)) = credentials(&proxy) {
                    via = via.with_auth(user, password);
                }
                via.call(to).await?
            } else if https {
                let mut via = Tunnel::new(at, direct.clone());
                if let Some(auth) = authorization(&proxy) {
                    via = via.with_auth(HeaderValue::from_str(&auth)?);
                }
                via.call(to).await?
            } else {
                return Ok(Conn::new(direct.call(at).await?, true));
            };
            let io = match https {
                true => direct.secure(io.into_inner(), &host).await?,
                false => io,
            };
            Ok(Conn::new(io, false))
        })
    }
}

impl Conn {
    fn new(io: Stream, forwarded: bool) -> Self {
        Conn {
            io,
            forwarded,
            uses: Uses::default(),
        }
    }
}

fn proxy_uri(proxy: &Url) -> Result<Uri, BoxError> {
    let port = proxy.port_or_known_default().unwrap_or(1080);
    let host = proxy.host_str().unwrap_or_default();
    Ok(format!("{}://{host}:{port}", proxy.scheme()).parse()?)
}

/// The user and password of an address, or None when it has neither.
pub fn credentials(url: &Url) -> Option<(String, String)> {
    if url.username().is_empty() && url.password().is_none() {
        return None;
    }
    let plain = |s: &str| {
        percent_encoding::percent_decode_str(s)
            .decode_utf8_lossy()
            .into_owned()
    };
    Some((
        plain(url.username()),
        plain(url.password().unwrap_or_default()),
    ))
}

/// The Basic authorization of an address that carries a user.
pub fn authorization(url: &Url) -> Option<String> {
    let (user, password) = credentials(url)?;
    let pair = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
    Some(format!("Basic {pair}"))
}
