//! A local editor, not an elevated RPC service. Only the CLI starts sessions.
use crate::{VERSION, policy::Plan};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Serialize)]
pub struct App {
    pub path: String,
    pub running: bool,
}
struct Local {
    host: String,
    bearer: String,
    en: bool,
    picker: tokio::sync::Semaphore,
}

async fn gate(State(s): State<Arc<Local>>, req: Request, next: Next) -> Response {
    let h = req.headers();
    let exact = |k: &str, v: &str| {
        h.get_all(k).iter().count() == 1 && h.get(k).is_some_and(|x| x.as_bytes() == v.as_bytes())
    };
    let allowed = exact("host", &s.host)
        && (!req.uri().path().starts_with("/api/")
            || (exact("authorization", &s.bearer)
                && exact("origin", &format!("http://{}", s.host))
                && req.method() == "POST"));
    let mut res = if allowed {
        next.run(req).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    };
    for (name, value) in [
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'none'; connect-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
        ),
    ] {
        res.headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    res
}

fn failure(msg: impl ToString) -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({"error":msg.to_string()})),
    )
        .into_response()
}
async fn catalog(State(state): State<Arc<Local>>) -> Response {
    #[cfg(windows)]
    let result = tokio::task::spawn_blocking(|| -> anyhow::Result<_> {
        Ok((
            crate::native::adapters()?,
            crate::catalog::apps(),
            crate::routing::services().ok(),
        ))
    })
    .await;
    #[cfg(not(windows))]
    let result = tokio::task::spawn_blocking(|| -> anyhow::Result<_> {
        Ok((
            Vec::<crate::policy::Adapter>::new(),
            Vec::<App>::new(),
            Some(Vec::<crate::policy::Service>::new()),
        ))
    })
    .await;
    match result {
        Ok(Ok((adapters, apps,services))) => {
            Json(json!({"adapters":adapters,"apps":apps,"services":services,"version":VERSION,"en":state.en}))
                .into_response()
        }
        Ok(Err(e)) => failure(e),
        Err(_) => failure("Catalog"),
    }
}
async fn preview(headers: axum::http::HeaderMap, Json(plan): Json<Plan>) -> Response {
    let english = headers.get("x-language").is_some_and(|v| v == "en");
    let validated = tokio::task::spawn_blocking(move || {
        crate::i18n::with_language(english, || -> anyhow::Result<Plan> {
            plan.validate()?;
            #[cfg(windows)]
            crate::native::preflight(&plan)?;
            Ok(plan)
        })
    })
    .await;
    match validated {
        Ok(Ok(p)) => Json(p).into_response(),
        Ok(Err(e)) => failure(e),
        Err(_) => failure("Preview"),
    }
}
async fn choose(State(s): State<Arc<Local>>) -> Response {
    let Ok(permit) = s.picker.try_acquire() else {
        return StatusCode::CONFLICT.into_response();
    };
    #[cfg(windows)]
    let res = tokio::task::spawn_blocking(crate::catalog::pick).await;
    #[cfg(not(windows))]
    let res = tokio::task::spawn_blocking(|| Ok::<Option<String>, anyhow::Error>(None)).await;
    drop(permit);
    match res {
        Ok(Ok(p)) => Json(json!({"path":p})).into_response(),
        Ok(Err(e)) => failure(e),
        Err(_) => failure("Dialog"),
    }
}
fn router(host: String, key: &str, en: bool) -> Router {
    let state = Arc::new(Local {
        host,
        bearer: format!("Bearer {key}"),
        en,
        picker: tokio::sync::Semaphore::new(1),
    });
    Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/editor.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/editor.css"),
                )
            }),
        )
        .route(
            "/editor.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/editor.js"),
                )
            }),
        )
        .route("/api/catalog", post(catalog))
        .route("/api/preview", post(preview))
        .route("/api/choose", post(choose))
        .layer(DefaultBodyLimit::max(65536))
        .layer(middleware::from_fn_with_state(state.clone(), gate))
        .with_state(state)
}
#[cfg(windows)]
pub fn serve() -> anyhow::Result<()> {
    use std::io::IsTerminal;
    anyhow::ensure!(
        !crate::catalog::elevated(),
        tr!(
            "Для Web запустите SplitTun без прав администратора.",
            "Run SplitTun without elevation for Web."
        )
    );
    anyhow::ensure!(
        std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
        "Interactive console required"
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let host = listener.local_addr()?.to_string();
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("RNG: {e}"))?;
        let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let url = format!("http://{host}/#{key}");
        let app = router(host, &key, crate::i18n::english());
        println!(
            "{}\n{url}\n{}",
            tr!(
                "Локальная ссылка с ключом. Не пересылайте её.",
                "Private local URL. Do not share it."
            ),
            tr!(
                "Enter: остановить Web. Оставьте окно открытым.",
                "Keep this window open. Enter stops Web."
            )
        );
        std::thread::spawn(move || crate::catalog::browse(&url));
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = std::io::stdin().read_line(&mut String::new());
            let _ = tx.send(());
        });
        tokio::select! {
            status=async{axum::serve(listener,app).await}=>status?,
            _=rx=>{}
        }
        Ok(())
    });
    runtime.shutdown_timeout(std::time::Duration::from_millis(500));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;
    const HOST: &str = "127.0.0.1:9156";
    const ORIGIN: &str = "http://127.0.0.1:9156";
    #[test]
    fn unique_editor_ids_and_local_mode() {
        let html = include_str!("../web/index.html");
        assert!(html.contains("data-mode=\"local\""));
        let mut ids = std::collections::HashSet::new();
        for part in html.split(" id=\"").skip(1) {
            let id = part.split('"').next().unwrap();
            assert!(ids.insert(id), "duplicate id {id}");
        }
        assert!(html.contains("type=\"search\" id=\"search\""));
        for id in [
            "adapters",
            "search",
            "apps",
            "check",
            "download",
            "browse",
            "path",
            "filename",
            "saveProfile",
            "exeform",
        ] {
            assert!(ids.contains(id), "missing {id}");
        }
        let main = html.split("</main>").next().unwrap();
        assert!(main.contains("id=\"path\"") && main.contains("id=\"saveProfile\""));
    }
    async fn call(path: &str, h: &str, o: &str, k: &str, b: &str) -> Response {
        let req = Request::builder()
            .uri(path)
            .method("POST")
            .header("host", h)
            .header("origin", o)
            .header("authorization", k)
            .header("content-type", "application/json")
            .body(Body::from(b.to_owned()))
            .unwrap();
        router(HOST.into(), "local-test", false)
            .oneshot(req)
            .await
            .unwrap()
    }
    #[tokio::test(flavor = "current_thread")]
    async fn authenticated_catalog() {
        let res = call("/api/catalog", HOST, ORIGIN, "Bearer local-test", "{}").await;
        assert_eq!(res.status(), 200);
        let data = axum::body::to_bytes(res.into_body(), 4_000_000)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(value["version"], VERSION);
        assert!(value["adapters"].is_array() && value["apps"].is_array());
        assert!(
            value["adapters"]
                .as_array()
                .unwrap()
                .iter()
                .all(|a| a.get("luid").is_none())
        );
    }
    #[tokio::test(flavor = "current_thread")]
    async fn api_requires_local_context() {
        for (h, o, k) in [
            (HOST, ORIGIN, ""),
            (HOST, "null", "Bearer local-test"),
            ("localhost:9156", ORIGIN, "Bearer local-test"),
        ] {
            assert_eq!(call("/api/catalog", h, o, k, "{}").await.status(), 403);
        }
    }
    #[tokio::test(flavor = "current_thread")]
    async fn no_apply_or_write_api() {
        for path in ["/api/session", "/api/apply", "/api/save"] {
            assert_eq!(
                call(path, HOST, ORIGIN, "Bearer local-test", "{}")
                    .await
                    .status(),
                404
            );
        }
    }
    #[tokio::test(flavor = "current_thread")]
    async fn invalid_profiles_rejected() {
        let invalid = include_str!("../example.json").replace("10.77.0.0/16", "0.0.0.0/0");
        assert_eq!(
            call("/api/preview", HOST, ORIGIN, "Bearer local-test", &invalid)
                .await
                .status(),
            422
        );
        assert_eq!(
            call(
                "/api/preview",
                HOST,
                ORIGIN,
                "Bearer local-test",
                &" ".repeat(65537)
            )
            .await
            .status(),
            413
        );
    }
    #[tokio::test(flavor = "current_thread")]
    async fn local_assets() {
        for path in ["/", "/editor.css", "/editor.js"] {
            let req = Request::builder()
                .uri(path)
                .header("host", HOST)
                .body(Body::empty())
                .unwrap();
            let res = router(HOST.into(), "local-test", false)
                .oneshot(req)
                .await
                .unwrap();
            assert_eq!(res.status(), 200);
            assert_eq!(res.headers()["cache-control"], "no-store");
            assert!(
                res.headers()["content-security-policy"]
                    .to_str()
                    .unwrap()
                    .contains("frame-ancestors 'none'")
            );
        }
    }
    #[cfg(not(windows))]
    #[tokio::test(flavor = "current_thread")]
    async fn editor_roundtrip() {
        let res = call(
            "/api/preview",
            HOST,
            ORIGIN,
            "Bearer local-test",
            include_str!("../example.json"),
        )
        .await;
        assert_eq!(res.status(), 200);
        let body = axum::body::to_bytes(res.into_body(), 65536).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Plan>(&body).unwrap(),
            serde_json::from_str::<Plan>(include_str!("../example.json")).unwrap()
        );
    }
}
