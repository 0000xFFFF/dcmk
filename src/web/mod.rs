//! Small web server: one page and a WebSocket that pushes JPEG frames.

use std::net::{IpAddr, SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use opencv::core::Vector;
use opencv::imgcodecs;
use tokio::sync::Semaphore;

use crate::frame::{Frame, Hub, Slot};

const MAX_CLIENTS: usize = 8;
const MIN_TOKEN: usize = 8;
const MAX_CONNECTIONS: usize = 64;
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
const PING_EVERY: Duration = Duration::from_secs(10);
/// A viewer that has not answered pings for this long is gone.
const SILENT_LIMIT: Duration = Duration::from_secs(30);

pub struct WebConfig {
    pub addr: SocketAddr,
    pub token: Option<String>,
    pub fps: u32,
}

struct Shared {
    hub: Arc<Hub>,
    token: Option<String>,
    interval: Duration,
    clients: Arc<Semaphore>,
    /// How many clients watch the composed view, so it is only produced then.
    view_watchers: Arc<AtomicUsize>,
}

/// Binds immediately (so errors are reported) and serves on its own thread.
pub fn start(cfg: WebConfig, hub: Arc<Hub>, view_watchers: Arc<AtomicUsize>) -> Result<SocketAddr> {
    if let Some(t) = &cfg.token {
        if t.len() < MIN_TOKEN {
            bail!("--web-token must be at least {MIN_TOKEN} characters");
        }
    } else if !cfg.addr.ip().is_loopback() {
        bail!(
            "refusing to show cameras on {} without --web-token",
            cfg.addr
        );
    }
    let listener =
        TcpListener::bind(cfg.addr).with_context(|| format!("cannot listen on {}", cfg.addr))?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let shared = Arc::new(Shared {
        hub,
        token: cfg.token,
        interval: Duration::from_secs(1) / cfg.fps.clamp(1, 30),
        clients: Arc::new(Semaphore::new(MAX_CLIENTS)),
        view_watchers,
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    std::thread::spawn(move || {
        let result: Result<()> = runtime.block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener)?;
            let app = Router::new()
                .route("/", get(|| async { Html(include_str!("index.html")) }))
                .route("/ws", get(upgrade))
                .with_state(shared);
            serve(listener, app).await
        });
        if let Err(e) = result {
            eprintln!("web server stopped: {e:#}");
        }
    });
    Ok(addr)
}

/// Like `axum::serve`, but strangers cannot pile up half open connections and
/// use up the file descriptors the camera streams need.
async fn serve(listener: tokio::net::TcpListener, app: Router) -> Result<()> {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => {
                eprintln!("web server: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        // Over the limit the connection is simply closed.
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let service = TowerToHyperService::new(app.clone());
        tokio::spawn(async move {
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIMEOUT)
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades()
                .await;
            drop(slot);
        });
    }
}

#[derive(serde::Deserialize)]
struct Params {
    #[serde(default)]
    source: String,
    #[serde(default)]
    token: String,
}

/// Compares without stopping at the first different byte.
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn is_loopback_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(""),
        None => host.split(':').next().unwrap_or(""),
    };
    name.eq_ignore_ascii_case("localhost")
        || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Blocks other web sites from reading the stream through the user's browser.
fn request_allowed(origin: Option<&str>, host: &str, has_token: bool) -> bool {
    // Without a token only loopback names are accepted (stops DNS rebinding).
    if !has_token && !is_loopback_host(host) {
        return false;
    }
    match origin {
        None => true, // Not a browser.
        Some(o) => o
            .split_once("://")
            .is_some_and(|(_, authority)| authority.eq_ignore_ascii_case(host)),
    }
}

async fn upgrade(
    State(shared): State<Arc<Shared>>,
    Query(params): Query<Params>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let host = text(header::HOST).unwrap_or("");
    let origin = headers
        .get(header::ORIGIN)
        .map(|v| v.to_str().unwrap_or("invalid"));
    if !request_allowed(origin, host, shared.token.is_some()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(token) = &shared.token
        && !same_secret(token, &params.token)
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let source = match params.source.as_str() {
        "" | "view" => None,
        s => match s.parse::<usize>() {
            Ok(n) if n < shared.hub.cameras.len() => Some(n),
            _ => return StatusCode::BAD_REQUEST.into_response(),
        },
    };
    let Ok(permit) = shared.clients.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(1024)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            if source.is_none() {
                shared.view_watchers.fetch_add(1, Ordering::Relaxed);
            }
            stream(socket, &shared, source).await;
            if source.is_none() {
                shared.view_watchers.fetch_sub(1, Ordering::Relaxed);
            }
        })
}

fn encode(frame: &Frame) -> Result<Vec<u8>> {
    let mut jpeg = Vector::<u8>::new();
    let options = Vector::<i32>::from_slice(&[imgcodecs::IMWRITE_JPEG_QUALITY, 75]);
    imgcodecs::imencode(".jpg", &**frame, &mut jpeg, &options)?;
    Ok(jpeg.as_slice().to_vec())
}

/// False if the client does not take the message in time.
async fn send(socket: &mut WebSocket, message: Message) -> bool {
    let sending = socket.send(message);
    matches!(
        tokio::time::timeout(Duration::from_secs(5), sending).await,
        Ok(Ok(()))
    )
}

async fn stream(mut socket: WebSocket, shared: &Shared, source: Option<usize>) {
    let slot: &Slot = match source {
        Some(n) => &shared.hub.cameras[n],
        None => &shared.hub.view,
    };
    let mut ticker = tokio::time::interval(shared.interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut sent = 0;
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut heard = tokio::time::Instant::now();
    loop {
        tokio::select! {
            // Reading is what notices that the client went away.
            message = socket.recv() => match message {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                Some(Ok(_)) => heard = tokio::time::Instant::now(),
            },
            _ = ping.tick() => {
                let silent = heard.elapsed() > SILENT_LIMIT;
                if silent || !send(&mut socket, Message::Ping(Default::default())).await {
                    break;
                }
            }
            _ = ticker.tick() => {
                let Some((seq, frame)) = slot.latest() else { continue };
                if seq == sent {
                    continue;
                }
                sent = seq;
                let Ok(Ok(jpeg)) = tokio::task::spawn_blocking(move || encode(&frame)).await else {
                    break;
                };
                if !send(&mut socket, Message::Binary(jpeg.into())).await {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_and_host_checks() {
        assert!(request_allowed(None, "127.0.0.1:8080", false));
        assert!(request_allowed(
            Some("http://localhost:8080"),
            "localhost:8080",
            false
        ));
        assert!(request_allowed(
            Some("http://[::1]:8080"),
            "[::1]:8080",
            false
        ));
        assert!(!request_allowed(
            Some("http://evil.example"),
            "localhost:8080",
            false
        ));
        assert!(!request_allowed(None, "evil.example:8080", false));
        assert!(!request_allowed(None, "127.0.0.1.evil.example", false));
        assert!(request_allowed(
            Some("http://10.0.0.5:8080"),
            "10.0.0.5:8080",
            true
        ));
        assert!(!request_allowed(Some("null"), "10.0.0.5:8080", true));
        assert!(same_secret("abcdefgh", "abcdefgh"));
        assert!(!same_secret("abcdefgh", "abcdefgx"));
        assert!(!same_secret("abcdefgh", "abc"));
    }

    #[test]
    fn refuses_unprotected_public_address() {
        let cfg = |addr: &str, token: Option<&str>| WebConfig {
            addr: addr.parse().unwrap(),
            token: token.map(str::to_string),
            fps: 5,
        };
        let go = |c| start(c, Arc::default(), Arc::default());
        assert!(go(cfg("0.0.0.0:0", None)).is_err());
        assert!(go(cfg("127.0.0.1:0", Some("short"))).is_err());
        assert!(go(cfg("127.0.0.1:0", None)).is_ok());
    }
}
