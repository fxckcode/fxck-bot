//! The page that configures a fresh install: how to write summaries, and which GitHub App.
//!
//! It only listens on this machine, and only for whoever holds the link printed in the
//! console. It stops as soon as the settings are saved.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result, ensure};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::watch;

use crate::config::{save, write_private};

/// Settings by environment variable name.
type Values = BTreeMap<String, String>;

const MIN_PASSWORD: usize = 12;

/// Name, program, and the npm package that provides it.
const AGENTS: [(&str, &str, Option<&str>); 4] = [
    (
        "claude",
        "claude-agent-acp",
        Some("@agentclientprotocol/claude-agent-acp"),
    ),
    ("codex", "codex-acp", Some("@agentclientprotocol/codex-acp")),
    ("opencode", "opencode", None),
    ("agy", "agy", None),
];

fn random_hex() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)
        .ok()
        .context("no randomness available")?;
    Ok(hex::encode(bytes))
}

fn on_path(file: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(file).is_file()))
}

/// The script an npm package runs. Windows cannot start npm's command wrappers directly.
fn npm_script(package: &str) -> Option<String> {
    let root = PathBuf::from(std::env::var_os("APPDATA")?)
        .join("npm/node_modules")
        .join(package);
    let manifest = std::fs::read(root.join("package.json")).ok()?;
    let manifest: serde_json::Value = serde_json::from_slice(&manifest).ok()?;
    let bin = &manifest["bin"];
    let script = bin
        .as_str()
        .or_else(|| bin.as_object()?.values().next()?.as_str())?;
    let script = root.join(script.trim_start_matches("./"));
    script
        .is_file()
        .then(|| script.to_string_lossy().replace('\\', "/"))
}

/// The settings that start an agent, or `None` when it is not installed.
fn detect(name: &str) -> Option<Values> {
    let (name, program, package) = *AGENTS.iter().find(|(n, ..)| *n == name)?;
    let mut values = Values::from([("ACP_AGENT".into(), name.into())]);
    if !cfg!(windows) {
        return on_path(program).then_some(values);
    }
    if on_path(&format!("{program}.exe")) {
        return Some(values);
    }
    let script = npm_script(package?).filter(|_| on_path("node.exe"))?;
    values.insert("ACP_COMMAND".into(), "node".into());
    values.insert("ACP_ARGS".into(), json!([script]).to_string());
    Some(values)
}

struct Setup {
    /// Proves the visitor read the console.
    token: String,
    address: SocketAddr,
    config: PathBuf,
    github_api: String,
    agents: BTreeMap<&'static str, Values>,
    /// Chosen in the first step, saved together with the GitHub App.
    draft: Mutex<Option<Values>>,
    done: watch::Sender<bool>,
}

#[derive(Deserialize)]
struct Visit {
    token: Option<String>,
}

#[derive(Deserialize)]
struct Choice {
    token: String,
    /// `api`, or the name of an agent.
    backend: String,
    #[serde(default)]
    api_key: String,
    password: String,
}

#[derive(Deserialize)]
struct Callback {
    code: String,
    state: String,
}

#[derive(Deserialize)]
struct App {
    id: u64,
    slug: String,
    pem: String,
    webhook_secret: Option<String>,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn page(status: StatusCode, title: &str, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title} · fxck-bot</title><style>\
         body{{font:16px/1.5 system-ui,sans-serif;max-width:32rem;margin:3rem auto;padding:0 1rem;\
         background:#0c0a18;color:#eeeaf8}}h1{{font-size:1.5rem}}label{{display:block;margin:.6rem 0}}\
         input[type=password]{{display:block;width:100%;box-sizing:border-box;padding:.5rem;\
         margin-top:.3rem;background:#171331;color:inherit;border:1px solid #3b3463;border-radius:6px}}\
         button,a.button{{display:inline-block;margin-top:1rem;padding:.6rem 1.2rem;border:0;\
         border-radius:6px;background:#d8ff5e;color:#14102a;font:inherit;font-weight:600;\
         text-decoration:none;cursor:pointer}}small{{color:#a9a3c4}}</style>\
         <h1>{title}</h1>{body}</html>"
    );
    (status, Html(html)).into_response()
}

fn refused() -> Response {
    page(
        StatusCode::FORBIDDEN,
        "Use the setup link",
        "<p>Open the link that fxck-bot printed in its console.</p>",
    )
}

fn form(setup: &Setup, status: StatusCode, problem: &str) -> Response {
    let agents: String = setup
        .agents
        .keys()
        .map(|name| {
            format!(
                "<label><input type=\"radio\" name=\"backend\" value=\"{name}\"> \
                 {name}, with the sign-in already on this computer</label>"
            )
        })
        .collect();
    let problem = if problem.is_empty() {
        String::new()
    } else {
        format!("<p role=\"alert\"><strong>{}</strong></p>", escape(problem))
    };
    let body = format!(
        "{problem}<form method=\"post\" action=\"/setup/backend\">\
         <input type=\"hidden\" name=\"token\" value=\"{token}\">\
         <p>Who writes the summaries?</p>{agents}\
         <label><input type=\"radio\" name=\"backend\" value=\"api\" checked> \
         Anthropic API</label>\
         <label>API key, only for the API<input type=\"password\" name=\"api_key\" \
         autocomplete=\"off\"></label>\
         <label>Password for the dashboard, {MIN_PASSWORD} characters or more\
         <input type=\"password\" name=\"password\" minlength=\"{MIN_PASSWORD}\" required \
         autocomplete=\"new-password\"></label>\
         <button>Continue</button></form>",
        token = setup.token,
    );
    page(status, "Set up fxck-bot", &body)
}

async fn start(State(setup): State<Arc<Setup>>, Query(visit): Query<Visit>) -> Response {
    if visit.token.as_deref() != Some(setup.token.as_str()) {
        return refused();
    }
    form(&setup, StatusCode::OK, "")
}

async fn choose(State(setup): State<Arc<Setup>>, Form(choice): Form<Choice>) -> Response {
    if choice.token != setup.token {
        return refused();
    }
    let wrong = |problem| form(&setup, StatusCode::BAD_REQUEST, problem);
    let password = choice.password.trim();
    if password.chars().count() < MIN_PASSWORD {
        return wrong("The password is too short.");
    }
    let mut values = if choice.backend == "api" {
        let key = choice.api_key.trim();
        if key.is_empty() {
            return wrong("The Anthropic API needs a key.");
        }
        Values::from([
            ("REVIEW_BACKEND".into(), "api".into()),
            ("ANTHROPIC_API_KEY".into(), key.into()),
        ])
    } else {
        // Only agents found on this computer: a free command would run anything.
        let Some(agent) = setup.agents.get(choice.backend.as_str()) else {
            return wrong("That agent is not installed.");
        };
        let mut values = agent.clone();
        values.insert("REVIEW_BACKEND".into(), "acp".into());
        values
    };
    values.insert("DASHBOARD_PASSWORD".into(), password.into());
    *setup.draft.lock().unwrap() = Some(values);

    let manifest = json!({
        "name": format!("fxck-bot-{}", &setup.token[..6]),
        "url": "https://github.com/fxckcode/fxck-bot",
        "redirect_url": format!("http://{}/setup/callback", setup.address),
        "public": false,
        "default_permissions": {
            "contents": "read",
            "pull_requests": "write",
            "issues": "write",
        },
        // This computer asks GitHub for news, so GitHub sends nothing.
        "hook_attributes": { "url": "https://example.com/webhook", "active": false },
    });
    let body = format!(
        "<p>GitHub creates an App that belongs to you, with access to read code and to write \
         on pull requests. You confirm it on GitHub.</p>\
         <form method=\"post\" action=\"https://github.com/settings/apps/new?state={token}\">\
         <input type=\"hidden\" name=\"manifest\" value=\"{manifest}\">\
         <button>Create the GitHub App</button></form>",
        token = setup.token,
        manifest = escape(&manifest.to_string()),
    );
    page(StatusCode::OK, "Connect GitHub", &body)
}

async fn convert(setup: &Setup, code: &str) -> Result<App> {
    ensure!(
        !code.is_empty()
            && code
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)),
        "that code is not valid"
    );
    let reply = reqwest::Client::new()
        .post(format!(
            "{}/app-manifests/{code}/conversions",
            setup.github_api
        ))
        .header("accept", "application/vnd.github+json")
        .header("user-agent", "fxck-bot")
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("GitHub did not answer: {}", e.without_url()))?;
    ensure!(
        reply.status().is_success(),
        "GitHub answered {}",
        reply.status()
    );
    // The body holds the private key, so a parse error says nothing about it.
    reply
        .json()
        .await
        .ok()
        .context("GitHub's answer was not understood")
}

fn store(setup: &Setup, mut values: Values, app: &App) -> Result<()> {
    let folder = setup.config.parent().unwrap_or(Path::new("."));
    let key = folder.join("github-app.pem");
    write_private(&key, app.pem.as_bytes())?;
    let secret = match &app.webhook_secret {
        Some(secret) => secret.clone(),
        None => random_hex()?,
    };
    let text = |path: PathBuf| path.to_string_lossy().into_owned();
    values.extend([
        ("GITHUB_APP_ID".into(), app.id.to_string()),
        ("GITHUB_BOT_LOGIN".into(), format!("{}[bot]", app.slug)),
        ("GITHUB_PRIVATE_KEY_PATH".into(), text(key)),
        ("GITHUB_WEBHOOK_SECRET".into(), secret),
        ("GITHUB_EVENTS".into(), "poll".into()),
        (
            "DASHBOARD_DB_PATH".into(),
            text(folder.join("history.sqlite")),
        ),
    ]);
    save(&setup.config, &values)
}

async fn callback(State(setup): State<Arc<Setup>>, Query(back): Query<Callback>) -> Response {
    if back.state != setup.token {
        return refused();
    }
    let failed = |problem: String| {
        let body = format!(
            "<p>{}</p><a class=\"button\" href=\"/setup?token={}\">Start again</a>",
            escape(&problem),
            setup.token
        );
        page(StatusCode::BAD_GATEWAY, "GitHub was not connected", &body)
    };
    let Some(values) = setup.draft.lock().unwrap().clone() else {
        return failed("Start from the first step.".into());
    };
    let app = match convert(&setup, &back.code).await {
        Ok(app) => app,
        Err(err) => return failed(format!("{err:#}")),
    };
    if let Err(err) = store(&setup, values, &app) {
        return failed(format!("{err:#}"));
    }
    let _ = setup.done.send(true);
    let body = format!(
        "<p>Saved. One step left: choose the repositories fxck-bot may work on.</p>\
         <a class=\"button\" href=\"https://github.com/apps/{slug}/installations/new\">\
         Install the App</a>\
         <p>Then open the <a href=\"/\">dashboard</a> and sign in with your password. New pull \
         requests are picked up within a minute.</p>",
        slug = escape(&app.slug),
    );
    page(StatusCode::OK, "Almost done", &body)
}

/// Sent with every page: the token is in the address, so it must not travel.
async fn protect(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let headers: &HeaderMap = request.headers();
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    // A web page could point its own name at this machine.
    let is_local = host.is_some_and(|h| {
        h.starts_with("127.0.0.1:") || h.starts_with("localhost:") || h.starts_with("[::1]:")
    });
    let mut response = if is_local {
        next.run(request).await
    } else {
        refused()
    };
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; \
             form-action 'self' https://github.com; base-uri 'none'; frame-ancestors 'none'",
        ),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ] {
        response
            .headers_mut()
            .insert(name, header::HeaderValue::from_static(value));
    }
    response
}

fn router(setup: Arc<Setup>) -> Router {
    Router::new()
        .route("/setup", get(start))
        .route("/setup/backend", post(choose))
        .route("/setup/callback", get(callback))
        .route(
            "/",
            get(async || {
                page(
                    StatusCode::OK,
                    "Not set up yet",
                    "<p>Open the setup link that fxck-bot printed in its console.</p>",
                )
            }),
        )
        .layer(axum::middleware::from_fn(protect))
        .with_state(setup)
}

/// Serves the setup page until the settings are saved or `stop` completes.
/// Returns whether they were saved.
pub async fn run(
    address: SocketAddr,
    config: PathBuf,
    github_api: String,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<bool> {
    ensure!(
        address.ip().is_loopback(),
        "setup only listens on this computer"
    );
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .with_context(|| format!("listening on {address}"))?;
    let (done, mut saved) = watch::channel(false);
    let setup = Arc::new(Setup {
        token: random_hex()?,
        address,
        config,
        github_api,
        agents: AGENTS
            .iter()
            .filter_map(|(name, ..)| Some((*name, detect(name)?)))
            .collect(),
        draft: Mutex::default(),
        done,
    });
    // Printed rather than logged, so log collectors do not keep it.
    println!(
        "\nfxck-bot is not set up yet. Open this link on this computer:\n\n  \
         http://{address}/setup?token={}\n",
        setup.token
    );
    let result = saved.clone();
    axum::serve(listener, router(setup))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = saved.wait_for(|saved| *saved) => {}
                () = stop => {}
            }
        })
        .await?;
    let was_saved = *result.borrow();
    Ok(was_saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Saved;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt as _;

    const PASSWORD: &str = "correct horse battery";

    fn setup(config: &Path, github_api: &str) -> Arc<Setup> {
        Arc::new(Setup {
            token: "a".repeat(64),
            address: "127.0.0.1:3001".parse().unwrap(),
            config: config.into(),
            github_api: github_api.into(),
            agents: BTreeMap::from([(
                "claude",
                Values::from([("ACP_AGENT".into(), "claude".into())]),
            )]),
            draft: Mutex::default(),
            done: watch::channel(false).0,
        })
    }

    async fn send(setup: &Arc<Setup>, request: Request<Body>) -> (StatusCode, String) {
        let response = router(setup.clone()).oneshot(request).await.unwrap();
        let status = response.status();
        let body = http_body_util::BodyExt::collect(response.into_body())
            .await
            .unwrap()
            .to_bytes();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    fn visit(path: &str) -> Request<Body> {
        Request::get(path)
            .header("host", "127.0.0.1:3001")
            .body(Body::empty())
            .unwrap()
    }

    fn submit(token: &str, backend: &str, password: &str) -> Request<Body> {
        Request::post("/setup/backend")
            .header("host", "127.0.0.1:3001")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(format!(
                "token={token}&backend={backend}&api_key=&password={password}"
            )))
            .unwrap()
    }

    #[tokio::test]
    async fn only_the_holder_of_the_link_gets_in() {
        let setup = setup(Path::new("unused"), "http://unused");
        let token = setup.token.clone();
        assert_eq!(send(&setup, visit("/setup")).await.0, StatusCode::FORBIDDEN);
        let wrong = submit("nope", "claude", PASSWORD);
        assert_eq!(send(&setup, wrong).await.0, StatusCode::FORBIDDEN);
        let back = visit("/setup/callback?code=abc&state=nope");
        assert_eq!(send(&setup, back).await.0, StatusCode::FORBIDDEN);
        let other_name = Request::get(format!("/setup?token={token}"))
            .header("host", "evil.example:3001")
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(&setup, other_name).await.0, StatusCode::FORBIDDEN);
        let right = visit(&format!("/setup?token={token}"));
        assert_eq!(send(&setup, right).await.0, StatusCode::OK);
        assert!(setup.draft.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn weak_passwords_and_unknown_agents_are_refused() {
        let setup = setup(Path::new("unused"), "http://unused");
        let token = setup.token.clone();
        for (backend, password) in [("claude", "short"), ("sh", PASSWORD), ("api", PASSWORD)] {
            let (status, _) = send(&setup, submit(&token, backend, password)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{backend}");
        }
        assert!(setup.draft.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn the_app_github_creates_is_saved_without_being_shown() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let github = format!("http://{}", listener.local_addr().unwrap());
        let fake = Router::new().route(
            "/app-manifests/abc/conversions",
            post(async || {
                axum::Json(json!({
                    "id": 42,
                    "slug": "my-bot",
                    "pem": "PRIVATE-KEY",
                    "webhook_secret": "HOOK-SECRET",
                }))
            }),
        );
        tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        let setup = setup(&config, &github);
        let token = setup.token.clone();
        send(&setup, submit(&token, "claude", PASSWORD)).await;

        let back = visit(&format!("/setup/callback?code=abc&state={token}"));
        let (status, body) = send(&setup, back).await;

        assert_eq!(status, StatusCode::OK);
        assert!(!body.contains("PRIVATE-KEY") && !body.contains("HOOK-SECRET"));
        let saved = Saved::load(&config).unwrap();
        let get = |name| {
            saved
                .get(|_| Err(std::env::VarError::NotPresent), name)
                .unwrap()
        };
        assert_eq!(get("GITHUB_APP_ID"), "42");
        assert_eq!(get("GITHUB_BOT_LOGIN"), "my-bot[bot]");
        assert_eq!(get("REVIEW_BACKEND"), "acp");
        assert_eq!(get("GITHUB_EVENTS"), "poll");
        assert_eq!(
            std::fs::read_to_string(get("GITHUB_PRIVATE_KEY_PATH")).unwrap(),
            "PRIVATE-KEY"
        );
    }
}
