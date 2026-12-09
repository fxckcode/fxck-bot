//! Local HTTP mock used by adapter tests.

use std::sync::{Arc, Mutex};

use axum::{
    Router,
    extract::Request,
    http::{HeaderMap, StatusCode},
};

#[derive(Clone, Debug)]
pub struct Captured {
    pub method: String,
    pub path_and_query: String,
    pub headers: HeaderMap,
    pub body: String,
}

pub type Log = Arc<Mutex<Vec<Captured>>>;

/// Starts a server on 127.0.0.1 answering every request with `handler`.
/// Returns its base URL and the log of captured requests.
pub async fn mock(
    handler: impl Fn(&Captured) -> (StatusCode, String) + Send + Sync + 'static,
) -> (String, Log) {
    let log: Log = Arc::default();
    let handler = Arc::new(handler);
    let app = Router::new().fallback({
        let log = log.clone();
        move |req: Request| {
            let (log, handler) = (log.clone(), handler.clone());
            async move {
                let (parts, body) = req.into_parts();
                let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
                let cap = Captured {
                    method: parts.method.to_string(),
                    path_and_query: parts
                        .uri
                        .path_and_query()
                        .map(|p| p.to_string())
                        .unwrap_or_default(),
                    headers: parts.headers,
                    body: String::from_utf8_lossy(&bytes).into_owned(),
                };
                let reply = handler(&cap);
                log.lock().unwrap().push(cap);
                reply
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), log)
}
