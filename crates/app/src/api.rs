use crate::{simulator, store::Store};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use gpuharvest_core::{Event, Snapshot};
use std::path::Path;

pub async fn serve(port: u16, path: &Path, market: crate::market::Feed) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let control = match std::env::var("GPUHARVEST_TOKEN") {
        Ok(token) => {
            ensure!(
                token.len() >= 32 && token.bytes().all(|b| b.is_ascii_graphic()),
                "use at least 32 printable ASCII characters without spaces for GPUHARVEST_TOKEN"
            );
            let store = Store::open(path, false).await?;
            store.run(Some(Event::Restart), false).await?;
            Some((store, format!("Bearer {token}")))
        }
        Err(_) => None,
    };
    eprintln!(
        "Simulation viewer at http://{} • control API {}",
        listener.local_addr()?,
        if control.is_some() {
            "enabled"
        } else {
            "disabled"
        }
    );
    axum::serve(listener, router(control, market)).await?;
    Ok(())
}

async fn authorize(State(expected): State<String>, request: Request, next: Next) -> Response {
    if request
        .headers()
        .get(header::AUTHORIZATION)
        .map(|h| h.as_bytes())
        != Some(expected.as_bytes())
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(request).await
}

#[cfg(target_os = "linux")]
pub async fn monitor(port: u16, show_trial: bool, market: crate::market::Feed) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let feed = crate::telemetry::start(show_trial)?;
    eprintln!(
        "Read-only NVIDIA monitor at http://{}",
        listener.local_addr()?
    );
    axum::serve(listener, monitor_router(feed, market)).await?;
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn monitor_router(feed: crate::telemetry::Feed, market: crate::market::Feed) -> Router {
    let app = public_routes(market)
        .route("/", get(async || Html(include_str!("../web/live.html"))))
        .route(
            "/live.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/live.js"),
                )
            }),
        )
        .route(
            "/api/v1/telemetry",
            get(move |headers: axum::http::HeaderMap| async move {
                // Reject cross-site requests, including DNS rebinding. No CORS or cookies.
                if !local(&headers, "monitor") {
                    return StatusCode::FORBIDDEN.into_response();
                }
                match feed.latest() {
                    Some(sample) => Json(sample).into_response(),
                    None => (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(serde_json::json!({"error":"telemetry_unavailable"})),
                    )
                        .into_response(),
                }
            }),
        );
    with_headers(app)
}

fn router(control: Option<(Store, String)>, market: crate::market::Feed) -> Router {
    let mut app =
        public_routes(market).route("/", get(async || Html(include_str!("../web/index.html"))));
    if let Some((store, token)) = control {
        let private = Router::new()
            .route(
                "/api/v1/status",
                get(async |State(store): State<Store>| respond(store.run(None, true).await)),
            )
            .route(
                "/api/v1/events",
                post(
                    async |State(store): State<Store>, Json(event): Json<Event>| {
                        respond(store.run(Some(event), false).await)
                    },
                ),
            )
            .route(
                "/api/v1/preview",
                post(
                    async |State(store): State<Store>, Json(event): Json<Event>| {
                        respond(store.run(Some(event), true).await)
                    },
                ),
            )
            .layer(middleware::from_fn_with_state(token, authorize))
            .with_state(store);
        app = app.merge(private);
    }
    with_headers(app)
}

async fn dry_run(Json(script): Json<crate::dry_run::Script>) -> Response {
    match crate::dry_run::run(&script) {
        Ok(report) => Json(report).into_response(),
        Err(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error":error.to_string()})),
        )
            .into_response(),
    }
}

pub(crate) fn local(headers: &axum::http::HeaderMap, key: &str) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.parse::<axum::http::uri::Authority>().ok());
    matches!(
        host.as_ref().map(|h| h.host()),
        Some("127.0.0.1" | "localhost")
    ) && headers.get("x-gpuharvest").is_some_and(|v| v == key)
}

type Quotes = Option<tokio::sync::watch::Receiver<Option<crate::market::Quote>>>;

fn current(feed: &Quotes) -> Result<crate::market::Quote, StatusCode> {
    let rx = feed.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    if rx.has_changed().is_err() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    rx.borrow()
        .clone()
        .filter(|q| q.fresh(crate::market::now()))
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)
}

fn market_routes(feed: Quotes) -> Router {
    Router::new()
        .route(
            "/api/v1/market/example",
            get(async || {
                Json(
                    crate::miner::replay(include_bytes!("../../../examples/rigel-kawpow.json"))
                        .expect("valid benchmark fixture"),
                )
            }),
        )
        .route(
            "/market",
            get(async || Html(include_str!("../web/market.html"))),
        )
        .route(
            "/market.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/market.js"),
                )
            }),
        )
        .route(
            "/market.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../web/market.css"),
                )
            }),
        )
        .route(
            "/api/v1/market",
            get(
                async |State(feed): State<Quotes>, headers: axum::http::HeaderMap| {
                    if !local(&headers, "market") {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    current(&feed).map(Json)
                },
            )
            .post(
                async |State(feed): State<Quotes>,
                       headers: axum::http::HeaderMap,
                       Json(inputs): Json<crate::market::Comparison>| {
                    if !local(&headers, "market") {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    let quote = current(&feed)?;
                    let rows = inputs
                        .evaluate(&quote, crate::market::now())
                        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
                    Ok(Json(serde_json::json!({"quote":quote,"estimates":rows})))
                },
            ),
        )
        .with_state(feed)
}

fn public_routes(market: crate::market::Feed) -> Router {
    let reports = std::sync::Arc::new(market.reports);
    market_routes(market.enabled.then(crate::market::feed))
        .route(
            "/api/v1/market/reports",
            get(move |headers: axum::http::HeaderMap| async move {
                if !local(&headers, "market") {
                    return StatusCode::FORBIDDEN.into_response();
                }
                Json(&*reports).into_response()
            }),
        )
        .route(
            "/dry-run",
            get(async || Html(include_str!("../web/dry-run.html"))),
        )
        .route(
            "/dry-run.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/dry-run.js"),
                )
            }),
        )
        .route(
            "/dry-run.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../web/dry-run.css"),
                )
            }),
        )
        .route(
            "/api/v1/simulation/dry-run",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    crate::dry_run::EXAMPLE,
                )
            })
            .post(dry_run),
        )
        .route("/lab", get(async || Html(include_str!("../web/lab.html"))))
        .route(
            "/lab.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/lab.js"),
                )
            }),
        )
        .route(
            "/dashboard.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../web/live.css"),
                )
            }),
        )
        .route(
            "/api/v1/simulation/mining",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    simulator::MINING,
                )
            })
            .post(
                async |Json(scenario): Json<gpuharvest_core::economics::Scenario>| match scenario
                    .evaluate()
                {
                    Ok(decisions) => Json(decisions).into_response(),
                    Err(message) => (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        Json(serde_json::json!({"error":message})),
                    )
                        .into_response(),
                },
            ),
        )
        .route(
            "/simulator",
            get(async || Html(include_str!("../web/index.html"))),
        )
        .route(
            "/style.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../web/style.css"),
                )
            }),
        )
        .route(
            "/app.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route(
            "/api/v1/onboarding/validate",
            post(async |Json(policy): Json<gpuharvest_core::Policy>| {
                respond(
                    Snapshot::new(&simulator::Simulator)
                        .plan(&Event::Configure { policy }, &simulator::Simulator)
                        .map_err(Into::into),
                )
            }),
        )
        .route("/favicon.ico", get(async || StatusCode::NO_CONTENT))
        .route("/healthz", get(async || "ok"))
        .route(
            "/api/v1/demo",
            get(async || {
                let events: Vec<Event> =
                    serde_json::from_str(simulator::DEMO).expect("bundled scenario");
                Json(simulator::replay(&events).expect("valid bundled scenario"))
            }),
        )
}

pub(crate) fn with_headers(app: Router) -> Router {
    app.layer(DefaultBodyLimit::max(8192))
        .layer(middleware::from_fn(async |request: Request, next: Next| {
            let mut response = next.run(request).await;
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
            response.headers_mut().insert(
                header::CONTENT_SECURITY_POLICY,
                "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
                    .parse()
                    .unwrap(),
            );
            response
        }))
}

fn respond(result: Result<Snapshot>) -> Response {
    match result {
        Ok(state) => Json(state).into_response(),
        Err(e) => {
            let (status, message) = match e.downcast_ref::<gpuharvest_core::Error>() {
                Some(err) => (StatusCode::CONFLICT, err.to_string()),
                None => (StatusCode::INTERNAL_SERVER_ERROR, "journal error".into()),
            };
            (status, Json(serde_json::json!({"error":message}))).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;

    #[tokio::test]
    async fn dry_run_is_isolated_from_the_simulation_journal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("simulation.db"), false).await?;
        let app = router(
            Some((store.clone(), "Bearer test".into())),
            Default::default(),
        );
        for (input, status) in [
            (crate::dry_run::EXAMPLE, 200),
            (r#"{"actions":[{"op":"advance","seconds":3601}]}"#, 422),
            (r#"{"actions":[{"op":"pause","paused":true}]}"#, 200),
        ] {
            let req = Request::post("/api/v1/simulation/dry-run")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(input))?;
            assert_eq!(app.clone().oneshot(req).await?.status(), status);
        }
        let state = store.run(None, true).await?;
        assert_eq!(state.revision, 0);
        assert!(!state.paused);
        Ok(())
    }

    #[tokio::test]
    async fn offline_lab_is_stateless_and_has_no_live_endpoint() -> Result<()> {
        let app = router(None, Default::default());
        let response = app
            .clone()
            .oneshot(Request::get("/api/v1/telemetry").body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), 404);
        for (input, status) in [
            (simulator::MINING, 200),
            (
                r#"{"devices":[],"tariff_milli_thb_kwh":0,"paused":false,"quote_age_s":0}"#,
                422,
            ),
        ] {
            let req = Request::post("/api/v1/simulation/mining")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(input))?;
            let response = app.clone().oneshot(req).await?;
            assert_eq!(response.status(), status);
        }
        Ok(())
    }

    #[tokio::test]
    async fn control_requires_auth_and_preview_never_commits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("test.db"), false).await?;
        let app = router(
            Some((store.clone(), "Bearer test".into())),
            Default::default(),
        );
        for (path, auth, status) in [
            ("events", "", 401),
            ("preview", "Bearer test", 200),
            ("events", "Bearer test", 200),
        ] {
            let req = Request::post(format!("/api/v1/{path}"))
                .header(header::AUTHORIZATION, auth)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"op":"pause","paused":true}"#))?;
            assert_eq!(app.clone().oneshot(req).await?.status(), status);
            assert_eq!(
                store.run(None, true).await?.paused,
                path == "events" && status == 200
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn market_requires_opt_in_local_requests_and_fresh_producers() -> Result<()> {
        let (tx, rx) = tokio::sync::watch::channel(None);
        let enabled = with_headers(market_routes(Some(rx)));
        let req = |host: &str, key: &str| {
            Request::get("/api/v1/market")
                .header("host", host)
                .header("x-gpuharvest", key)
                .body(Body::empty())
                .unwrap()
        };
        let local_req = || req("127.0.0.1:8787", "market");
        assert_eq!(
            router(None, Default::default())
                .oneshot(local_req())
                .await?
                .status(),
            404
        );
        assert_eq!(enabled.clone().oneshot(local_req()).await?.status(), 503);
        let now = crate::market::now();
        let mut quote = crate::market::Quote {
            nicehash_date_s: now,
            bitkub_date_s: now,
            expires_s: now + 300,
            btc_bid_satang: 100,
            femto_btc_per_gh_day: Default::default(),
        };
        tx.send_replace(Some(quote.clone()));
        for (host, key, code) in [
            ("localhost", "market", 200),
            ("localhost", "", 403),
            ("outside.test", "market", 403),
        ] {
            let res = enabled.clone().oneshot(req(host, key)).await?;
            assert_eq!(res.status(), code);
            assert_eq!(res.headers()["cache-control"], "no-store");
        }
        quote.expires_s = now;
        tx.send_replace(Some(quote.clone()));
        assert_eq!(enabled.clone().oneshot(local_req()).await?.status(), 503);
        quote.expires_s = now + 300;
        tx.send_replace(Some(quote));
        drop(tx);
        assert_eq!(enabled.oneshot(local_req()).await?.status(), 503);
        Ok(())
    }
}
