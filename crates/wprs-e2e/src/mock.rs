//! Local loopback mock HTTP server for deterministic zero-internet testing of
//! updater feeds, container deploy hooks, outbound webhooks, and redirect traps.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::E2eResult;

/// A single request captured by [`MockServer`].
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl RecordedRequest {
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Canned response returned for a registered path.
#[derive(Debug, Clone)]
pub struct MockReply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl MockReply {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.into().into_bytes(),
        }
    }

    pub fn text(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "text/plain; charset=utf-8".into())],
            body: body.into().into_bytes(),
        }
    }

    pub fn redirect(location: impl Into<String>) -> Self {
        Self {
            status: 302,
            headers: vec![("Location".into(), location.into())],
            body: Vec::new(),
        }
    }
}

#[derive(Default)]
struct MockState {
    routes: Mutex<BTreeMap<String, MockReply>>,
    recorded: Mutex<Vec<RecordedRequest>>,
}

/// Running loopback Axum mock server that shuts down on `Drop`.
pub struct MockServer {
    pub port: u16,
    state: Arc<MockState>,
    shutdown: Option<oneshot::Sender<()>>,
}

impl MockServer {
    /// Start a mock HTTP server on an ephemeral loopback port.
    pub async fn start() -> E2eResult<Self> {
        Self::start_on(0).await
    }

    /// Start a mock HTTP server on a specific loopback port (or 0 for ephemeral).
    pub async fn start_on(port: u16) -> E2eResult<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .await
            .map_err(|e| format!("mock server bind 127.0.0.1:{port} failed: {e}"))?;
        let bound_port = listener
            .local_addr()
            .map_err(|e| format!("mock server local_addr failed: {e}"))?
            .port();
        let state = Arc::new(MockState::default());
        let app = Router::new().fallback(handle_any).with_state(state.clone());

        let (tx, rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = rx.await;
                })
                .await;
        });

        Ok(Self {
            port: bound_port,
            state,
            shutdown: Some(tx),
        })
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// Register or replace a canned response for an exact request path (e.g. `"/stable.json"`).
    pub fn set_route(&self, path: impl Into<String>, reply: MockReply) {
        self.state
            .routes
            .lock()
            .expect("mock routes lock")
            .insert(path.into(), reply);
    }

    /// Return a snapshot of all recorded requests.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.state
            .recorded
            .lock()
            .expect("mock recorded lock")
            .clone()
    }

    /// Clear recorded requests.
    pub fn clear_requests(&self) {
        self.state
            .recorded
            .lock()
            .expect("mock recorded lock")
            .clear();
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

async fn handle_any(State(state): State<Arc<MockState>>, req: Request) -> Response {
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(str::to_string);
    let mut headers = BTreeMap::new();
    for (k, v) in req.headers() {
        if let Ok(s) = v.to_str() {
            headers.insert(k.as_str().to_ascii_lowercase(), s.to_string());
        }
    }
    let body = axum::body::to_bytes(req.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap_or_else(|_| Bytes::new())
        .to_vec();

    state
        .recorded
        .lock()
        .expect("mock recorded lock")
        .push(RecordedRequest {
            method,
            path: path.clone(),
            query,
            headers,
            body,
        });

    let reply = state
        .routes
        .lock()
        .expect("mock routes lock")
        .get(&path)
        .cloned()
        .unwrap_or_else(|| MockReply::json(200, r#"{"ok":true}"#));

    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::OK);
    let mut hdr_map = HeaderMap::new();
    for (k, v) in reply.headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            hdr_map.insert(name, val);
        }
    }
    (status, hdr_map, reply.body).into_response()
}
