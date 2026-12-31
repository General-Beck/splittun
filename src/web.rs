use crate::{
    desktop::{self, DesktopRequest, DesktopResponse},
    model::{MAX_REQUEST, Request, Response},
    service,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response as HttpResponse},
    routing::{get, post},
};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
#[cfg(feature = "desktop")]
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

#[cfg(feature = "desktop")]
const CODE_LIFETIME: Duration = Duration::from_secs(60);

struct Web {
    loopback: bool,
    socket: PathBuf,
    host: String,
    origin: String,
    token: String,
    /// Single-use codes. Command lines are public, so the browser never gets the key there.
    #[cfg(feature = "desktop")]
    codes: Mutex<Vec<(String, Instant)>>,
}

pub(crate) fn random_key() -> Result<String> {
    let mut random = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    Ok(random.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(feature = "desktop")]
impl Web {
    fn redeem(&self, code: &str) -> bool {
        let mut codes = self.codes.lock().unwrap_or_else(|e| e.into_inner());
        codes.retain(|(_, made)| made.elapsed() < CODE_LIFETIME);
        let before = codes.len();
        codes.retain(|(known, _)| known != code);
        codes.len() < before
    }
}

fn header<'a>(h: &'a HeaderMap, key: &str) -> Option<&'a str> {
    h.get(key)?.to_str().ok()
}

fn english(h: &HeaderMap) -> bool {
    match header(h, "accept-language").and_then(|v| v.split([',', ';', '-']).next()) {
        Some(s) if s.eq_ignore_ascii_case("ru") => false,
        Some(s) if s.eq_ignore_ascii_case("en") => true,
        _ => crate::i18n::english(),
    }
}

fn message(h: &HeaderMap, ru: &str, en: &str) -> String {
    if english(h) {
        en.to_owned()
    } else {
        ru.to_owned()
    }
}

fn authorized(s: &Web, h: &HeaderMap) -> bool {
    header(h, "host") == Some(s.host.as_str())
        && header(h, "origin") == Some(s.origin.as_str())
        && header(h, "authorization") == Some(s.token.as_str())
}

fn protected(mut r: HttpResponse) -> HttpResponse {
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    ] {
        r.headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    r
}

fn asset(web: &Web, h: &HeaderMap, kind: &'static str, text: &'static str) -> HttpResponse {
    if header(h, "host") != Some(web.host.as_str()) {
        return protected(StatusCode::FORBIDDEN.into_response());
    }
    protected(([("content-type", kind)], text).into_response())
}

static INDEX: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let build = crate::about::info();
    include_str!("../web/index.html")
        .replace("{{VERSION}}", build.version)
        .replace("{{ARCH}}", build.arch)
        .replace("{{DEB_ARCH}}", build.deb_arch)
        .replace("{{LANG}}", crate::i18n::language())
        .replace(
            "{{EDITION}}",
            if cfg!(feature = "desktop") {
                "desktop"
            } else {
                "cli"
            },
        )
});

async fn index(State(s): State<Arc<Web>>, h: HeaderMap) -> HttpResponse {
    asset(&s, &h, "text/html; charset=utf-8", INDEX.as_str())
}
async fn css(State(s): State<Arc<Web>>, h: HeaderMap) -> HttpResponse {
    asset(
        &s,
        &h,
        "text/css; charset=utf-8",
        include_str!("../web/style.css"),
    )
}
async fn js(State(s): State<Arc<Web>>, h: HeaderMap) -> HttpResponse {
    asset(
        &s,
        &h,
        "text/javascript; charset=utf-8",
        include_str!("../web/app.js"),
    )
}
async fn api(State(s): State<Arc<Web>>, h: HeaderMap, body: Bytes) -> HttpResponse {
    if !authorized(&s, &h) {
        return protected(
            (
                StatusCode::FORBIDDEN,
                Json(Response::Error(message(
                    &h,
                    "Нет доступа к Web UI",
                    "Access to the Web UI was denied",
                ))),
            )
                .into_response(),
        );
    }
    let req: Request = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(_) => {
            return protected(
                (
                    StatusCode::BAD_REQUEST,
                    Json(Response::Error(message(
                        &h,
                        "Некорректный запрос",
                        "Invalid request",
                    ))),
                )
                    .into_response(),
            );
        }
    };
    if matches!(req, Request::Ready { .. } | Request::Route { .. }) {
        return protected(StatusCode::FORBIDDEN.into_response());
    }
    let (code, response) = match tokio::task::spawn_blocking({
        let en = english(&h);
        move || crate::i18n::with_language(en, || service::rpc(&s.socket, req))
    })
    .await
    {
        Ok(Ok(response)) => (StatusCode::OK, response),
        Ok(Err(e)) => (StatusCode::CONFLICT, Response::Error(format!("{e:#}"))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Response::Error(message(
                &h,
                "Служба недоступна",
                "The service is unavailable",
            )),
        ),
    };
    protected((code, Json(response)).into_response())
}

async fn desktop_api(State(s): State<Arc<Web>>, h: HeaderMap, body: Bytes) -> HttpResponse {
    if !authorized(&s, &h) {
        return protected(
            (
                StatusCode::FORBIDDEN,
                Json(DesktopResponse::Error(message(
                    &h,
                    "Нет доступа к Web UI",
                    "Access to the Web UI was denied",
                ))),
            )
                .into_response(),
        );
    }
    let req: DesktopRequest = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(_) => {
            return protected(
                (
                    StatusCode::BAD_REQUEST,
                    Json(DesktopResponse::Error(message(
                        &h,
                        "Некорректный запрос",
                        "Invalid request",
                    ))),
                )
                    .into_response(),
            );
        }
    };
    if !s.loopback
        && matches!(
            req,
            DesktopRequest::TargetUnits { .. } | DesktopRequest::TargetAdd { .. }
        )
    {
        return protected(
            (
                StatusCode::CONFLICT,
                Json(DesktopResponse::Error(message(
                    &h,
                    "Пути и службы доступны только локально",
                    "Paths and services are local only",
                ))),
            )
                .into_response(),
        );
    }
    let (code, response) = match tokio::task::spawn_blocking({
        let en = english(&h);
        move || crate::i18n::with_language(en, || desktop::handle(&s.socket, req))
    })
    .await
    {
        Ok(Ok(response)) => (StatusCode::OK, response),
        Ok(Err(e)) => (
            StatusCode::CONFLICT,
            DesktopResponse::Error(format!("{e:#}")),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            DesktopResponse::Error(message(
                &h,
                "Список приложений недоступен",
                "Application list unavailable",
            )),
        ),
    };
    protected((code, Json(response)).into_response())
}

/// Exchanges a single-use code from the tray for the key of this Web UI.
#[cfg(feature = "desktop")]
async fn login(State(s): State<Arc<Web>>, h: HeaderMap, body: Bytes) -> HttpResponse {
    let local = header(&h, "host") == Some(s.host.as_str())
        && header(&h, "origin") == Some(s.origin.as_str());
    let code = serde_json::from_slice::<String>(&body).unwrap_or_default();
    let (status, answer) = if local && s.redeem(&code) {
        let key = s.token.trim_start_matches("Bearer ");
        (
            StatusCode::OK,
            serde_json::json!({"type": "key", "data": key}),
        )
    } else {
        (
            StatusCode::FORBIDDEN,
            serde_json::json!({"type": "error", "data": message(&h, "Ссылка уже использована или устарела. Откройте SplitTun из трея ещё раз.", "This link expired or was already used. Open SplitTun from the tray again.")}),
        )
    };
    protected((status, Json(answer)).into_response())
}

pub struct Server {
    listener: tokio::net::TcpListener,
    web: Arc<Web>,
}

#[cfg(feature = "desktop")]
pub struct Opener(Arc<Web>);

#[cfg(feature = "desktop")]
impl Opener {
    pub fn url(&self) -> Result<String> {
        let code = random_key()?;
        let mut codes = self.0.codes.lock().unwrap_or_else(|e| e.into_inner());
        codes.retain(|(_, made)| made.elapsed() < CODE_LIFETIME);
        codes.push((code.clone(), Instant::now()));
        Ok(format!("{}/#once={code}", self.0.origin))
    }
}

impl Server {
    pub async fn bind(socket: &Path, port: u16) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
        let web = web_state(socket, listener.local_addr()?, "http", &random_key()?);
        Ok(Self { listener, web })
    }
    #[cfg(feature = "desktop")]
    pub fn opener(&self) -> Opener {
        Opener(self.web.clone())
    }
    pub async fn serve(self) -> Result<()> {
        axum::serve(self.listener, router(self.web)).await?;
        Ok(())
    }
}

fn web_state(socket: &Path, addr: std::net::SocketAddr, scheme: &str, key: &str) -> Arc<Web> {
    let host = if matches!((scheme, addr.port()), ("https", 443) | ("http", 80)) {
        match addr.ip() {
            std::net::IpAddr::V6(ip) => format!("[{ip}]"),
            ip => ip.to_string(),
        }
    } else {
        addr.to_string()
    };
    Arc::new(Web {
        loopback: addr.ip().is_loopback(),
        socket: socket.to_owned(),
        origin: format!("{scheme}://{host}"),
        host,
        token: format!("Bearer {key}"),
        #[cfg(feature = "desktop")]
        codes: Mutex::default(),
    })
}

pub(crate) fn https_router(
    socket: &Path,
    addr: std::net::SocketAddr,
    key: &str,
) -> (String, Router) {
    let state = web_state(socket, addr, "https", key);
    (state.origin.clone(), router(state))
}

fn router(state: Arc<Web>) -> Router {
    let app = Router::new()
        .route("/", get(index))
        .route("/style.css", get(css))
        .route("/app.js", get(js))
        .route("/api", post(api))
        .route("/api/desktop", post(desktop_api));
    #[cfg(feature = "desktop")]
    let app = if state.origin.starts_with("http://") {
        app.route("/api/login", post(login))
    } else {
        app
    };
    app.layer(DefaultBodyLimit::max(MAX_REQUEST as usize))
        .with_state(state)
}

#[tokio::main]
pub async fn run(socket: PathBuf, options: crate::web_net::Options) -> Result<()> {
    ensure!(
        unsafe { libc::geteuid() } != 0,
        "{}",
        tr!(
            "Web UI не должен запускаться от root",
            "Run the Web UI as a regular user"
        )
    );
    let status = service::status(&socket).context(tr!(
        "Не удалось подключиться к службе",
        "Could not connect to the service"
    ))?;
    if options.network() {
        return crate::web_net::run(&socket, options, &status.interfaces).await;
    }
    let server = Server::bind(&socket, options.port).await?;
    let key = server.web.token.trim_start_matches("Bearer ");
    println!("SplitTun Web UI: {}/#key={key}", server.web.origin);
    server.serve().await
}
