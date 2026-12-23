//! Who may talk to the dashboard, and the connection that keeps the page up to date.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use futures_util::Stream;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::watch;

use super::api::{self, ApiError};
use super::auth::SignIn;
use super::{Dashboard, assets};
use crate::history::now_ms;

const COOKIE: &str = "fxckbot_session";
const MAX_BODY: usize = 4 * 1024;
/// Changes that arrive together reach the page as one.
const GATHER: Duration = Duration::from_millis(250);
const CHECK_SESSION_EVERY: Duration = Duration::from_secs(15);

const HEADERS: [(HeaderName, &str); 6] = [
    (
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; \
         img-src 'self' data:; connect-src 'self'; form-action 'self'; base-uri 'none'; \
         frame-ancestors 'none'",
    ),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::X_FRAME_OPTIONS, "DENY"),
    (header::REFERRER_POLICY, "no-referrer"),
    (
        HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    ),
    (
        HeaderName::from_static("cross-origin-resource-policy"),
        "same-origin",
    ),
];

/// Whoever is behind a request.
#[derive(Debug, Clone)]
pub struct Visitor {
    pub operator: &'static str,
    pub ip: String,
}

#[derive(Clone)]
struct Stop(watch::Receiver<bool>);

fn router(app: Arc<Dashboard>, stop: watch::Receiver<bool>) -> Router {
    let private = Router::new()
        .route("/health", get(api::health))
        .route("/queue", get(api::queue))
        .route("/reviews/running", get(api::running_reviews))
        .route("/reviews/{id}", get(api::review))
        .route("/activity", get(api::activity))
        .route("/deliveries/{id}", get(api::delivery))
        .route("/deliveries/{id}/retry", post(api::retry))
        .route("/prs", get(api::prs))
        .route("/errors", get(api::errors))
        .route("/agents", get(api::agents))
        .route("/settings", get(api::settings))
        .route("/audit", get(api::audit))
        .route("/version", get(api::version))
        .route("/stream", get(stream))
        .route_layer(middleware::from_fn_with_state(app.clone(), only_signed_in));
    let open = Router::new()
        .route("/session", get(session))
        .route("/login", post(login))
        .route("/logout", post(logout))
        .fallback(async || ApiError::no_route())
        .method_not_allowed_fallback(async || {
            let message = "That route does not accept this method.";
            ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "bad_method", message)
        });
    Router::new()
        .nest("/api", open.merge(private))
        .fallback(async |request: Request| assets::get(request.uri().path()))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(Extension(Stop(stop)))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

fn text(headers: &HeaderMap, name: impl header::AsHeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}

/// The host without its port.
fn is_this_machine(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "::1"
}

/// Whether the page that sent a request is this dashboard. Programs send neither header.
fn comes_from_here(headers: &HeaderMap) -> bool {
    if let Some(site) = text(headers, "sec-fetch-site") {
        return site == "same-origin";
    }
    match (text(headers, header::ORIGIN), text(headers, header::HOST)) {
        (None, _) => true,
        (Some(origin), Some(host)) => origin.split_once("://").is_some_and(|(_, o)| o == host),
        (Some(_), None) => false,
    }
}

fn token(headers: &HeaderMap) -> Option<&str> {
    text(headers, header::COOKIE)?
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(name, value)| (name == COOKIE).then_some(value))
}

/// Runs before everything else.
async fn guard(State(app): State<Arc<Dashboard>>, mut request: Request, next: Next) -> Response {
    let headers = request.headers();
    let refuse = |message| ApiError::new(StatusCode::FORBIDDEN, "forbidden", message);
    // Without a password, a web page could point its own name at this machine and read
    // everything. Its name would still be in the Host header.
    let is_strange =
        !app.sessions.are_needed() && !text(headers, header::HOST).is_some_and(is_this_machine);
    let mut response = if is_strange {
        refuse("Open the dashboard as localhost.").into_response()
    } else if request.method() != Method::GET && !comes_from_here(headers) {
        refuse("This request comes from another site.").into_response()
    } else {
        let ip = request.extensions().get::<ConnectInfo<SocketAddr>>();
        let visitor = Visitor {
            operator: if app.sessions.are_needed() {
                "operator"
            } else {
                "local"
            },
            ip: ip.map_or_else(|| "unknown".into(), |a| a.0.ip().to_canonical().to_string()),
        };
        request.extensions_mut().insert(visitor);
        next.run(request).await
    };
    for (name, value) in HEADERS {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
        .headers_mut()
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    response
}

async fn only_signed_in(
    State(app): State<Arc<Dashboard>>,
    request: Request,
    next: Next,
) -> Response {
    if app.sessions.is_open(token(request.headers())) {
        return next.run(request).await;
    }
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "no_session",
        "Sign in to continue.",
    )
    .into_response()
}

async fn session(State(app): State<Arc<Dashboard>>, headers: HeaderMap) -> Json<Value> {
    Json(json!({
        "login": app.sessions.are_needed(),
        "open": app.sessions.is_open(token(&headers)),
    }))
}

#[derive(Deserialize)]
struct Login {
    password: String,
}

fn cookie(headers: &HeaderMap, value: &str, seconds: u64) -> HeaderValue {
    let is_https = text(headers, "x-forwarded-proto").is_some_and(|p| p.starts_with("https"));
    let secure = if is_https { "; Secure" } else { "" };
    let text =
        format!("{COOKIE}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={seconds}{secure}");
    // The value is made of hexadecimal digits, so this never fails.
    HeaderValue::from_str(&text).unwrap_or(HeaderValue::from_static(""))
}

async fn login(
    State(app): State<Arc<Dashboard>>,
    Extension(who): Extension<Visitor>,
    headers: HeaderMap,
    Json(Login { password }): Json<Login>,
) -> Response {
    let unknown = Visitor {
        operator: "unknown",
        ..who.clone()
    };
    match app.sessions.sign_in(&password) {
        SignIn::Accepted(token) => {
            app.audit(&who, "login", "", "ok").await;
            let set = cookie(&headers, &token, app.config.session.as_secs());
            ([(header::SET_COOKIE, set)], Json(json!({}))).into_response()
        }
        SignIn::Wrong => {
            app.audit(&unknown, "login_failed", "", "refused").await;
            let message = "That password is not correct.";
            ApiError::new(StatusCode::UNAUTHORIZED, "bad_credentials", message).into_response()
        }
        SignIn::Locked { wait, is_new } => {
            if is_new {
                app.audit(&unknown, "login_failed", "", "refused").await;
            }
            let mut error = ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "locked",
                "Too many attempts.",
            );
            error.until = Some(now_ms() + i64::try_from(wait.as_millis()).unwrap_or(0));
            error.into_response()
        }
    }
}

async fn logout(
    State(app): State<Arc<Dashboard>>,
    Extension(who): Extension<Visitor>,
    headers: HeaderMap,
) -> Response {
    if let Some(token) =
        token(&headers).filter(|t| app.sessions.are_needed() && app.sessions.is_open(Some(t)))
    {
        app.sessions.close(token);
        app.audit(&who, "logout", "", "ok").await;
    }
    let clear = cookie(&headers, "", 0);
    ([(header::SET_COOKIE, clear)], Json(json!({}))).into_response()
}

/// Says that something changed, never what: the page asks for what it shows.
/// It ends with the session, and when the bot stops.
async fn stream(
    State(app): State<Arc<Dashboard>>,
    Extension(Stop(stop)): Extension<Stop>,
    headers: HeaderMap,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let token = token(&headers).map(str::to_owned);
    let mut changes = app.sources.history.changes();
    changes.mark_changed();
    let events = futures_util::stream::unfold((app, token, changes, stop), async |state| {
        let (app, token, mut changes, mut stop) = state;
        loop {
            tokio::select! {
                _ = stop.wait_for(|stop| *stop) => return None,
                changed = changes.changed() => {
                    changed.ok()?;
                    break;
                }
                () = tokio::time::sleep(CHECK_SESSION_EVERY) => {
                    if !app.sessions.is_open(token.as_deref()) {
                        return None;
                    }
                }
            }
        }
        if !app.sessions.is_open(token.as_deref()) {
            return None;
        }
        tokio::time::sleep(GATHER).await;
        let version = *changes.borrow_and_update();
        let event = Event::default().event("change").data(version.to_string());
        Some((Ok(event), (app, token, changes, stop)))
    });
    Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

/// Serves the dashboard until `stop` is true.
pub async fn serve(app: Arc<Dashboard>, stop: watch::Receiver<bool>) -> Result<()> {
    ensure!(
        !app.config.is_exposed(),
        "DASHBOARD_PASSWORD is required when DASHBOARD_BIND is not localhost"
    );
    let address = app.config.address;
    let listener = TcpListener::bind(address)
        .await
        .with_context(|| format!("listening on {address}"))?;
    serve_on(app, listener, stop).await
}

pub(super) async fn serve_on(
    app: Arc<Dashboard>,
    listener: TcpListener,
    stop: watch::Receiver<bool>,
) -> Result<()> {
    tracing::info!(address = %listener.local_addr()?, "dashboard ready");
    let watcher = tokio::spawn(app.clone().watch());
    let service = router(app, stop.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let mut stopped = stop;
    let result = axum::serve(listener, service)
        .with_graceful_shutdown(async move {
            let _ = stopped.wait_for(|stop| *stop).await;
        })
        .await;
    watcher.abort();
    Ok(result?)
}
