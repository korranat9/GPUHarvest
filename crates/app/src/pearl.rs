//! User-triggered public reference price. No yield data or execution.
use crate::{api, market};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::sync::Mutex;

const URL: &str = "https://api.coingecko.com/api/v3/simple/price?ids=pearl-2&vs_currencies=thb&include_last_updated_at=true";

#[derive(Deserialize)]
struct Response {
    #[serde(rename = "pearl-2")]
    pearl: Price,
}
#[derive(Clone, Copy, Deserialize, Serialize)]
struct Price {
    thb: f64,
    last_updated_at: u64,
}

impl Price {
    fn valid(self, now: u64) -> bool {
        self.thb.is_finite()
            && self.thb > 0.0
            && self.thb <= 100_000_000.0
            && self.last_updated_at <= now.saturating_add(30)
            && now < self.last_updated_at.saturating_add(300)
    }
}
fn fetch() -> Result<Price> {
    let (_, body) = market::get(&market::client(true), URL)?;
    let price = serde_json::from_slice::<Response>(&body)?.pearl;
    ensure!(price.valid(market::now()), "invalid or stale price");
    Ok(price)
}
pub fn routes() -> Router {
    let cache = Arc::new(Mutex::new(None::<(std::time::Instant, Option<Price>)>));
    Router::new().route(
        "/api/v1/shadow/pearl/price",
        get(move |headers: HeaderMap| async move {
            if !api::local(&headers, "shadow") {
                return Err(StatusCode::FORBIDDEN);
            }
            let mut saved = cache.lock().await;
            if saved.is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(60)) {
                let price = tokio::task::spawn_blocking(fetch)
                    .await
                    .ok()
                    .and_then(Result::ok);
                *saved = Some((std::time::Instant::now(), price));
            }
            saved
                .and_then(|(_, p)| p)
                .filter(|p| p.valid(market::now()))
                .map(Json)
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)
        }),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn price_must_match_asset_and_be_fresh() {
        let p =
            serde_json::from_str::<Response>(r#"{"pearl-2":{"thb":2.1,"last_updated_at":400}}"#)
                .unwrap()
                .pearl;
        assert!(p.valid(699));
        assert!(!p.valid(700));
        assert!(!p.valid(369));
        assert!(!Price { thb: 0.0, ..p }.valid(400));
        assert!(
            serde_json::from_str::<Response>(r#"{"pearl":{"thb":2.1,"last_updated_at":400}}"#)
                .is_err()
        );
    }
}
