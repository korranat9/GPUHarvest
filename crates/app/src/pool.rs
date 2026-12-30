//! Read-only 2Miners Ergo account snapshots. Never echo the address or raw body.
use crate::market;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};

pub fn address(path: &Path) -> Result<String> {
    ensure!(path.is_file(), "expected a public address file");
    let mut input = String::new();
    std::fs::File::open(path)?
        .take(128)
        .read_to_string(&mut input)?;
    ensure!(input.len() < 128, "address file too large");
    let s = input.trim();
    ensure!(
        matches!(s.len(), 42 | 62)
            && s.starts_with("bc1")
            && s[3..]
                .bytes()
                .all(|c| b"qpzry9x8gf2tvdw0s3jn54khce6mua7l".contains(&c)),
        "expected a lowercase Bitcoin mainnet receiving address"
    );
    Ok(s.into())
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    last_share: Option<u64>,
    balance: Option<u64>,
    immature: Option<u64>,
    paid: Option<u64>,
    pending: Option<u64>,
}
#[derive(Deserialize, Serialize)]
struct Period {
    #[serde(
        rename(deserialize = "inverval"),
        alias = "interval",
        alias = "seconds"
    )]
    seconds: u64,
    reward: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    updated_at: u64,
    shares_valid: u64,
    shares_invalid: u64,
    shares_stale: u64,
    payments_total: u64,
    #[serde(rename = "24hreward")]
    reward_day: u64,
    stats: Stats,
    sumrewards: Vec<Period>,
}
fn parse(bytes: &[u8], now: u64) -> Result<Snapshot> {
    let mut s: Snapshot = serde_json::from_slice(bytes)
        .ok()
        .context("invalid pool response")?;
    let t = s.updated_at / 1000;
    ensure!(
        t <= now.saturating_add(30) && now.saturating_sub(t) < 300,
        "stale pool response"
    );
    s.sumrewards
        .retain(|p| matches!(p.seconds, 3600 | 43200 | 86400 | 604800 | 2592000));
    Ok(s)
}
fn request(id: &str) -> Result<Snapshot> {
    let url = format!("https://erg.2miners.com/api/accounts/{id}");
    let (_, body) = market::get(&market::client(true), &url)
        .ok()
        .context("pool account unavailable")?;
    parse(&body, market::now())
}
pub fn fetch(path: &Path) -> Result<serde_json::Value> {
    let account = request(&address(path)?)?;
    Ok(serde_json::json!({"pool":"2Miners Ergo","amounts":"raw pool units","account":account}))
}

async fn archive(db: &sqlx::SqlitePool, key: &[u8], snapshot: &Snapshot) -> Result<Vec<Snapshot>> {
    let mut tx = db.begin().await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS pool_checks (account_key BLOB NOT NULL, observed_ms INTEGER NOT NULL, summary TEXT NOT NULL, PRIMARY KEY(account_key, observed_ms))").execute(&mut *tx).await?;
    let at = i64::try_from(snapshot.updated_at)?;
    sqlx::query(
        "INSERT INTO pool_checks VALUES (?, ?, ?) ON CONFLICT(account_key, observed_ms) DO NOTHING",
    )
    .bind(key)
    .bind(at)
    .bind(serde_json::to_string(snapshot)?)
    .execute(&mut *tx)
    .await?;
    let rows = sqlx::query_scalar::<_, String>(
        "SELECT summary FROM pool_checks WHERE account_key=? ORDER BY observed_ms DESC LIMIT 10",
    )
    .bind(key)
    .fetch_all(&mut *tx)
    .await?;
    let history = rows
        .iter()
        .map(|row| serde_json::from_str::<Snapshot>(row))
        .collect::<serde_json::Result<Vec<_>>>()?;
    ensure!(
        history
            .first()
            .is_some_and(|s| s.updated_at == snapshot.updated_at),
        "pool timestamp regressed"
    );
    tx.commit().await?;
    Ok(history)
}

async fn check(db: sqlx::SqlitePool, path: std::path::PathBuf) -> Result<serde_json::Value> {
    use sha2::{Digest, Sha256};
    let (key, account) = tokio::task::spawn_blocking(move || -> Result<_> {
        let id = address(&path)?;
        Ok((Sha256::digest(id.as_bytes()), request(&id)?))
    })
    .await??;
    let history = archive(&db, &key, &account).await?;
    Ok(serde_json::json!({"account":account,"history":history}))
}

pub fn routes(db: sqlx::SqlitePool) -> axum::Router {
    use axum::{
        Json, Router,
        http::{HeaderMap, StatusCode},
        routing::get,
    };
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    let Some(path) = std::env::var_os("GPUHARVEST_POOL_ADDRESS_FILE").map(std::path::PathBuf::from)
    else {
        return Router::new();
    };
    let cache = Arc::new(tokio::sync::Mutex::new(
        None::<(Instant, Option<serde_json::Value>)>,
    ));
    Router::new().route(
        "/api/v1/shadow/pool",
        get(move |headers: HeaderMap| async move {
            if !crate::api::local(&headers, "shadow") {
                return Err(StatusCode::FORBIDDEN);
            }
            let mut saved = cache.lock().await;
            if saved
                .as_ref()
                .is_none_or(|(start, _)| start.elapsed() >= Duration::from_secs(60))
            {
                let report = check(db, path).await.ok();
                *saved = Some((Instant::now(), report));
            }
            saved
                .as_ref()
                .and_then(|(_, v)| v.clone())
                .filter(|v| {
                    v["account"]["updatedAt"]
                        .as_u64()
                        .is_some_and(|t| market::now().saturating_sub(t / 1000) < 300)
                })
                .map(Json)
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn history_is_idempotent_ordered_and_account_scoped() -> Result<()> {
        let db = sqlx::SqlitePool::connect("sqlite::memory:").await?;
        let mut s = Snapshot {
            updated_at: 1000,
            shares_valid: 1,
            shares_invalid: 0,
            shares_stale: 0,
            payments_total: 0,
            reward_day: 0,
            stats: Stats {
                last_share: None,
                balance: None,
                immature: None,
                paid: None,
                pending: None,
            },
            sumrewards: vec![Period {
                seconds: 86400,
                reward: 0,
            }],
        };
        for _ in 0..2 {
            assert_eq!(archive(&db, b"a", &s).await?.len(), 1);
        }
        s.updated_at = 2000;
        assert_eq!(archive(&db, b"a", &s).await?[1].updated_at, 1000);
        assert_eq!(archive(&db, b"b", &s).await?.len(), 1);
        s.updated_at = 1500;
        assert!(archive(&db, b"a", &s).await.is_err());
        s.updated_at = 3000;
        assert_eq!(archive(&db, b"a", &s).await?.len(), 3);
        Ok(())
    }
    #[test]
    fn filters_private_data_and_rejects_stale() {
        let raw=br#"{"updatedAt":1000000,"sharesValid":1,"sharesInvalid":0,"sharesStale":0,"paymentsTotal":0,"24hreward":0,"stats":{"lastShare":1},"workers":{"secret":{}},"sumrewards":[{"inverval":86400,"reward":0}]}"#;
        let s = parse(raw, 1001).unwrap();
        assert_eq!(s.stats.balance, None);
        assert_eq!(s.sumrewards[0].seconds, 86400);
        assert!(!serde_json::to_string(&s).unwrap().contains("secret"));
        assert!(parse(raw, 1300).is_err());
        assert!(parse(raw, 900).is_err());
        assert!(parse(b"{}", 1000).is_err());
    }
}
