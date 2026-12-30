//! Read-only observation and persistent simulated assignments. No executor.
mod forecast;
mod ledger;
mod settings;
use crate::{
    api,
    market::{Inputs, Quote},
    miner::{Benchmark, Source},
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use gpuharvest_core::{
    Health,
    economics::{Decision, Fixture, Profile, Scenario},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use settings::Settings;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(clap::Args, Clone, Copy)]
pub struct Options {
    /// Trusted GPUHarvest monitor on 127.0.0.1 with market reports.
    #[arg(long,value_parser=clap::value_parser!(u16).range(1024..))]
    monitor_port: u16,
    #[arg(long,default_value_t=8788,value_parser=clap::value_parser!(u16).range(1024..))]
    port: u16,
    #[arg(long,value_parser=clap::value_parser!(u32).range(..=1000000))]
    tariff_milli_thb_kwh: Option<u32>,
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u16).range(..=10000))]
    fee_bps: u16,
}

#[derive(Deserialize)]
struct Sample {
    sampled_at_ms: u64,
    sequence: u64,
    devices: Vec<Card>,
}
#[derive(Deserialize)]
struct Card {
    index: u32,
    health: Health,
    #[serde(flatten)]
    activity: Activity,
    temperature_c: Option<u32>,
    power_mw: Option<u32>,
    #[serde(default)]
    history: Vec<Reading>,
}
#[derive(Default, Deserialize, Serialize)]
struct Activity {
    fan_percent: Option<u32>,
    processes: Option<usize>,
    compute_processes: Option<usize>,
    graphics_processes: Option<usize>,
    gpu_percent: Option<u32>,
    memory_used_mib: Option<u64>,
    memory_total_mib: Option<u64>,
}

#[derive(Deserialize)]
struct Reading {
    at_ms: u64,
    temperature_c: Option<u32>,
}
impl Card {
    fn thermal(&self, at: u64, cooling: &mut BTreeMap<u32, u64>) -> Health {
        let peak = if self.temperature_c.is_some_and(|t| t >= 72) {
            Some(at)
        } else {
            self.history
                .iter()
                .filter(|r| r.at_ms <= at && r.temperature_c.is_some_and(|t| t >= 72))
                .map(|r| r.at_ms)
                .max()
        };
        if let Some(t) = peak.filter(|t| at - t < 30_000) {
            let last = cooling.entry(self.index).or_default();
            *last = (*last).max(t);
        }
        let Some(temp) = self.temperature_c else {
            return Health::Unknown;
        };
        if let Some(last) = cooling.get(&self.index) {
            if at.saturating_sub(*last) < 30_000 || temp > 65 {
                return Health::Hot;
            }
            cooling.remove(&self.index);
        }
        self.health
    }
}
struct Frame {
    sample: Sample,
    quote: Quote,
    reports: Vec<Benchmark>,
}

fn read<T: DeserializeOwned>(agent: &ureq::Agent, port: u16, path: &str, key: &str) -> Result<T> {
    let mut response = agent
        .get(format!("http://127.0.0.1:{port}/api/v1/{path}"))
        .header("X-GPUHarvest", key)
        .call()?;
    ensure!(response.status() == 200, "unexpected monitor status");
    Ok(serde_json::from_slice(
        &response
            .body_mut()
            .with_config()
            .limit(512 * 1024)
            .read_to_vec()?,
    )?)
}
fn observe(agent: &ureq::Agent, port: u16, quote: Quote) -> Result<Frame> {
    Ok(Frame {
        reports: read(agent, port, "market/reports", "market").context("Reports unavailable")?,
        quote,
        sample: read(agent, port, "telemetry", "monitor").context("Telemetry unavailable")?,
    })
}

#[derive(Serialize)]
struct Row {
    activity: Activity,
    temperature_c: Option<u32>,
    power_mw: Option<u32>,
    efficiency: BTreeMap<String, f64>,
    #[serde(skip)]
    profiles: Vec<Profile>,
    restriction: Option<&'static str>,
    index: u32,
    health: Health,
    decision: Decision,
    selected_w: Option<u16>,
}
#[derive(Serialize)]
struct View {
    sequence: u64,
    sampled_at_ms: u64,
    valid_until_ms: u64,
    quote: Quote,
    rows: Vec<Row>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Change {
    at_ms: u64,
    device: u32,
    from: Option<String>,
    to: Option<String>,
    reason: String,
}
#[derive(Default)]
struct Planner {
    paused: bool,
    settings: Settings,
    cooling: BTreeMap<u32, u64>,
    running: BTreeMap<u32, (String, u64)>,
    last: Option<(u64, u64)>,
    changes: VecDeque<Change>,
}

impl Planner {
    fn plan(&mut self, frame: Frame, options: Options, ms: u64) -> Result<View> {
        let Frame {
            sample,
            quote,
            reports,
        } = frame;
        let now = ms / 1000;
        let mut expires = sample.sampled_at_ms.saturating_add(3000);
        ensure!(
            sample.sampled_at_ms <= ms && ms < expires,
            "Stale telemetry or clock skew"
        );
        if let Some((seq, time)) = self.last {
            ensure!(
                sample.sequence >= seq
                    && sample.sequence - seq <= 1
                    && sample.sampled_at_ms >= time
                    && sample.sampled_at_ms - time < 3000
                    && (sample.sequence != seq || sample.sampled_at_ms == time),
                "Monitor restarted or sampling gap"
            );
        }
        ensure!(quote.fresh(now), "Invalid or stale market");
        expires = expires.min(quote.expires_s.saturating_mul(1000));
        let mut inventory = BTreeMap::new();
        for card in sample.devices {
            let temp = card.temperature_c;
            let state = card.thermal(sample.sampled_at_ms, &mut self.cooling);
            let health = match (state, card.activity.processes) {
                (Health::Ready, None) => Health::Unknown,
                (Health::Ready, Some(1..)) => Health::External,
                (h, _) => h,
            };
            ensure!(
                inventory
                    .insert(card.index, (health, temp, card.power_mw, card.activity))
                    .is_none(),
                "Ambiguous inventory"
            );
        }
        ensure!(
            !inventory.is_empty() && (1..=16).contains(&reports.len()),
            "Missing inventory or reports"
        );
        let mut profiles = BTreeMap::<u32, Vec<Profile>>::new();
        let mut efficiency = BTreeMap::<u32, BTreeMap<String, f64>>::new();
        let mut seen = BTreeSet::new();
        let Options {
            tariff_milli_thb_kwh,
            fee_bps,
            ..
        } = options;
        let tariff_milli_thb_kwh = tariff_milli_thb_kwh.unwrap_or(4300);
        for benchmark in reports {
            ensure!(
                !matches!(benchmark.source, Source::Fixture),
                "Synthetic report rejected"
            );
            let algorithm = benchmark.algorithm;
            let input = Inputs {
                benchmark,
                tariff_milli_thb_kwh,
                fee_bps,
            };
            let projections = quote
                .project(&input, now)
                .context("Invalid or expired benchmark or missing rate")?;
            expires = expires.min(
                input
                    .benchmark
                    .measured_s
                    .saturating_add(86400)
                    .saturating_mul(1000),
            );
            for row in &input.benchmark.devices {
                efficiency.entry(row.device).or_default().insert(
                    format!("{algorithm:?}"),
                    row.mean_hs as f64 / f64::from(row.mean_w) / 1e6,
                );
            }
            for p in projections {
                ensure!(
                    inventory.contains_key(&p.device) && seen.insert((p.device, algorithm)),
                    "Unmapped or duplicate benchmark"
                );
                profiles.entry(p.device).or_default().push(p.profile);
            }
        }
        let mut rows = Vec::new();
        for (id, (health, temperature_c, power_mw, activity)) in inventory {
            let all = profiles.remove(&id).unwrap_or_default();
            let mut choices = all.clone();
            let restriction = if self.paused && health == Health::Ready {
                Some("Paused by operator")
            } else if health == Health::Ready {
                self.settings
                    .restrict(id, sample.sampled_at_ms, tariff_milli_thb_kwh, &mut choices)
            } else {
                None
            };
            let active = self
                .running
                .get(&id)
                .filter(|(name, _)| choices.iter().any(|p| p.name == *name));
            let device = Fixture {
                id: id.to_string(),
                health,
                current: active.map(|a| a.0.clone()),
                dwell_s: active.map_or(0, |a| (ms.saturating_sub(a.1) / 1000).min(600) as u32),
                profiles: choices,
            };
            let power: BTreeMap<_, _> = device
                .profiles
                .iter()
                .map(|p| (p.name.clone(), p.incremental_w))
                .collect();
            let mut decisions = Scenario {
                devices: vec![device],
                tariff_milli_thb_kwh,
                quote_age_s: now.saturating_sub(quote.nicehash_date_s.min(quote.bitkub_date_s))
                    as u32,
                paused: restriction.is_some(),
            }
            .evaluate()
            .map_err(anyhow::Error::msg)?;
            rows.push(Row {
                activity,
                temperature_c,
                power_mw,
                efficiency: efficiency.remove(&id).unwrap_or_default(),
                profiles: all,
                restriction,
                index: id,
                health,
                selected_w: decisions[0]
                    .selected
                    .as_ref()
                    .and_then(|n| power.get(n).copied()),
                decision: decisions.remove(0),
            });
        }
        Ok(View {
            sequence: sample.sequence,
            sampled_at_ms: sample.sampled_at_ms,
            valid_until_ms: expires,
            quote,
            rows,
        })
    }

    fn tick(&mut self, frame: Result<Frame>, options: Options, ms: u64) -> Result<View> {
        let result = frame.and_then(|frame| self.plan(frame, options, ms));
        let mut next = BTreeMap::new();
        let mut reasons = BTreeMap::new();
        self.last = None;
        if let Ok(view) = &result {
            self.last = Some((view.sequence, view.sampled_at_ms));
            for row in &view.rows {
                let id = row.index;
                reasons.insert(
                    id,
                    row.restriction.map(str::to_owned).unwrap_or_else(|| {
                        format!("{:?} / {:?}", row.health, row.decision.outcome)
                    }),
                );
                if let Some(name) = &row.decision.selected {
                    let since = self
                        .running
                        .get(&id)
                        .filter(|a| a.0 == *name)
                        .map_or(ms, |a| a.1);
                    next.insert(id, (name.clone(), since));
                }
            }
        }
        for &device in self
            .running
            .keys()
            .chain(next.keys())
            .collect::<BTreeSet<_>>()
        {
            let from = self.running.get(&device).map(|a| a.0.clone());
            let to = next.get(&device).map(|a| a.0.clone());
            if from != to {
                let reason = reasons.remove(&device).unwrap_or_else(|| {
                    result
                        .as_ref()
                        .err()
                        .map_or_else(|| "Device missing".into(), ToString::to_string)
                });
                self.changes.push_front(Change {
                    at_ms: ms,
                    device,
                    from,
                    to,
                    reason,
                });
            }
        }
        self.running = next;
        result
    }
}

fn clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

async fn load_pause(pool: &sqlx::SqlitePool) -> Result<bool> {
    sqlx::query("CREATE TABLE IF NOT EXISTS shadow_pause (id INTEGER PRIMARY KEY CHECK(id=1), paused INTEGER NOT NULL CHECK(paused IN (0,1)))").execute(pool).await?;
    Ok(
        sqlx::query_scalar::<_, bool>("SELECT paused FROM shadow_pause WHERE id=1")
            .fetch_optional(pool)
            .await?
            .unwrap_or(false),
    )
}

async fn save_pause(pool: &sqlx::SqlitePool, paused: bool) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO shadow_pause VALUES(1,?)")
        .bind(paused)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn serve(options: Options, path: &std::path::Path) -> Result<()> {
    ensure!(
        options.port != options.monitor_port,
        "choose a separate dashboard port"
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", options.port)).await?;
    let mut ledger = ledger::Ledger::open(path, options.monitor_port).await?;
    let pool = ledger.pool.clone();
    let mut options = options;
    let saved: Option<i64> = sqlx::query_scalar("SELECT price FROM shadow_tariff WHERE id=1")
        .fetch_optional(&pool)
        .await?;
    options.tariff_milli_thb_kwh = Some(
        options
            .tariff_milli_thb_kwh
            .or(saved.map(|v| v as u32))
            .unwrap_or(4300),
    );
    let initial = Settings::load(&pool, options.tariff_milli_thb_kwh.unwrap_or(4300)).await?;
    let (prices, mut updates) = tokio::sync::watch::channel(initial);
    let mut archive = forecast::Archive::open(pool.clone()).await?;
    let history = pool.clone();
    let measured = pool.clone();
    let previous = prices.clone();
    let baseline = prices.clone();
    let (publish, latest) = tokio::sync::watch::channel(None);
    let read_rules = prices.clone();
    let save_rules = prices.clone();
    let settings = std::sync::Arc::new(tokio::sync::Mutex::new(pool.clone()));
    let editing = settings.clone();
    let control = settings.clone();
    let (pause_tx, pause_rx) = tokio::sync::watch::channel(load_pause(&pool).await?);
    let reporting = pool.clone();
    let accounts = pool.clone();
    let runtime = tokio::runtime::Handle::current();
    let (tx, rx) = tokio::sync::watch::channel(None);
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_millis(600)))
            .build()
            .into();
        let mut planner = ledger.restore(clock());
        let mut warnings = Vec::new();
        while !tx.is_closed() {
            let start = Instant::now();
            let quote = read::<Quote>(&agent, options.monitor_port, "market", "market")
                .context("Market unavailable");
            let frame = quote
                .as_ref()
                .map_err(|_| anyhow::anyhow!("Market unavailable"))
                .and_then(|q| observe(&agent, options.monitor_port, q.clone()));
            if let Ok(q) = quote
                && let Err(err) = runtime.block_on(archive.record(clock(), &q, frame.as_ref().ok()))
            {
                eprintln!("Market archive failed: {err:#}");
                return;
            }
            let now = clock();
            // Keep the previous price through the last observed interval.
            if frame.as_ref().ok().map(|f| f.sample.sequence) != planner.last.map(|t| t.0)
                || planner.last.is_none()
            {
                planner.settings = updates.borrow_and_update().clone();
            }
            let observed = frame.as_ref().map_or(now, |f| f.sample.sampled_at_ms);
            options.tariff_milli_thb_kwh = Some(planner.settings.price(observed));
            planner.paused = *pause_rx.borrow();
            let result = planner.tick(frame, options, now);
            if let Err(err) = runtime.block_on(ledger.save(&mut planner, result.as_ref().ok(), now))
            {
                eprintln!("Shadow ledger commit failed: {err:#}");
                return;
            }
            publish.send_replace(result.as_ref().ok().map(forecast::Snapshot::from));
            let current = match &result {
                Err(err) => vec![err.to_string()],
                Ok(v) => v
                    .rows
                    .iter()
                    .filter(|r| matches!(r.health, Health::Hot | Health::Stale | Health::Unknown))
                    .map(|r| format!("GPU {} · {:?}", r.index, r.health))
                    .collect(),
            };
            if current != warnings {
                if current.is_empty() {
                    eprintln!("Shadow observations recovered");
                } else {
                    eprintln!("Shadow alert · {}", current.join(", "));
                }
                warnings = current;
            }
            let deadline = result.as_ref().map_or(now + 3000, |v| v.valid_until_ms);
            let data = serde_json::json!({
                "mode":"simulation",
                "paused":planner.paused,
                "peak":planner.settings.is_peak(observed),
                "tariff_milli_thb_kwh":options.tariff_milli_thb_kwh,
                "fee_bps":options.fee_bps,
                "view":result.as_ref().ok(),
                "error":result.as_ref().err().map(ToString::to_string),
                "changes":ledger.recent,
                "ledger":ledger.summary()
            });
            if tx.send(Some((start, deadline, data))).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500).saturating_sub(start.elapsed()));
        }
    });
    #[derive(Deserialize)]
    struct Page {
        before: Option<i64>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Tariff {
        tariff_milli_thb_kwh: u32,
    }
    let manual = latest.clone();
    let policy = prices.clone();
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Pause {
        paused: bool,
    }
    let app = Router::new()
        .route(
            "/api/v1/shadow/pause",
            axum::routing::post(
                move |headers: HeaderMap, Json(request): Json<Pause>| async move {
                    if !api::local(&headers, "shadow") {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    let pool = control.lock().await;
                    save_pause(&pool, request.paused)
                        .await
                        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                    pause_tx
                        .send(request.paused)
                        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                    Ok(StatusCode::NO_CONTENT)
                },
            ),
        )
        .merge(crate::pearl::routes())
        .merge(crate::pool::routes(accounts))
        .route(
            "/api/v1/shadow/pearl",
            axum::routing::post(
                move |headers: HeaderMap, Json(input): Json<forecast::Pearl>| async move {
                    if !api::local(&headers, "shadow") {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
                    manual.has_changed().map_err(|_| unavailable)?;
                    let now = clock();
                    let snap = manual
                        .borrow()
                        .clone()
                        .filter(|v| v.deadline > now)
                        .ok_or(unavailable)?;
                    let settings = policy.borrow().clone();
                    tokio::task::spawn_blocking(move || {
                        forecast::pearl(snap, settings, input, now.div_ceil(60000) * 60000)
                    })
                    .await
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                },
            ),
        )
        .route(
            "/api/v1/shadow/reference-devices",
            get(move |headers: HeaderMap| async move {
                if !api::local(&headers, "shadow") {
                    return Err(StatusCode::FORBIDDEN);
                }
                forecast::Archive::devices(&measured)
                    .await
                    .map(Json)
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
            }),
        )
        .route(
            "/api/v1/shadow/backtest",
            axum::routing::post(
                move |headers: HeaderMap, Json(draft): Json<Settings>| async move {
                    if !api::local(&headers, "shadow") {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    let baseline = previous.borrow().clone();
                    forecast::Archive::compare(history, baseline, draft, options.fee_bps).await
                },
            ),
        )
        .route(
            "/api/v1/shadow/forecast",
            axum::routing::post(
                move |headers: HeaderMap, Json(request): Json<forecast::Request>| async move {
                    if !api::local(&headers, "shadow") {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    if latest.has_changed().is_err() {
                        return Err(StatusCode::SERVICE_UNAVAILABLE);
                    }
                    let snapshot = latest
                        .borrow()
                        .clone()
                        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
                    let rules = baseline.borrow().clone();
                    forecast::compare(snapshot, rules, request, options.fee_bps).await
                },
            ),
        )
        .route(
            "/settings",
            get(async || axum::response::Html(include_str!("../web/settings.html"))),
        )
        .route(
            "/settings.js",
            get(async || {
                (
                    [(axum::http::header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/settings.js"),
                )
            }),
        )
        .route(
            "/api/v1/shadow/settings",
            get(move |headers: HeaderMap| async move {
                if !api::local(&headers, "shadow") {
                    return Err(StatusCode::FORBIDDEN);
                }
                Ok(Json(read_rules.borrow().clone()))
            })
            .post(
                move |headers: HeaderMap, Json(rules): Json<Settings>| async move {
                    if !api::local(&headers, "shadow") {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    let writer = editing.lock().await;
                    rules.save(&writer).await?;
                    save_rules
                        .send(rules)
                        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                    Ok(StatusCode::NO_CONTENT)
                },
            ),
        )
        .route(
            "/api/v1/shadow/reports",
            get(move |headers: HeaderMap| async move {
                if !api::local(&headers, "shadow") {
                    return Err(StatusCode::FORBIDDEN);
                }
                ledger::reports(&reporting)
                    .await
                    .map(Json)
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
            }),
        )
        .route(
            "/api/v1/shadow/tariff",
            axum::routing::post(
                move |headers: HeaderMap, Json(body): Json<Tariff>| async move {
                    if !api::local(&headers, "shadow") {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    let value = body.tariff_milli_thb_kwh;
                    if value > 1_000_000 {
                        return Err(StatusCode::UNPROCESSABLE_ENTITY);
                    }
                    let writer = settings.lock().await;
                    let mut rules = prices.borrow().clone();
                    rules.flat = value;
                    rules.save(&writer).await?;
                    prices
                        .send(rules)
                        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                    Ok(StatusCode::NO_CONTENT)
                },
            ),
        )
        .route(
            "/api/v1/shadow/history",
            get(
                move |headers: HeaderMap,
                      axum::extract::Query(page): axum::extract::Query<Page>| async move {
                    if !api::local(&headers, "shadow") {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    let rows = ledger::history(&pool, page.before.unwrap_or(i64::MAX))
                        .await
                        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                    Ok(Json(rows))
                },
            ),
        )
        .route(
            "/",
            get(async || axum::response::Html(include_str!("../web/shadow.html"))),
        )
        .route(
            "/style.css",
            get(async || {
                (
                    [(axum::http::header::CONTENT_TYPE, "text/css")],
                    include_str!("../web/style.css"),
                )
            }),
        )
        .route(
            "/shadow.css",
            get(async || {
                (
                    [(axum::http::header::CONTENT_TYPE, "text/css")],
                    include_str!("../web/shadow.css"),
                )
            }),
        )
        .route(
            "/shadow.js",
            get(async || {
                (
                    [(axum::http::header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/shadow.js"),
                )
            }),
        )
        .route(
            "/api/v1/shadow",
            get(move |headers: HeaderMap| async move {
                if !api::local(&headers, "shadow") {
                    return Err(StatusCode::FORBIDDEN);
                }
                if rx.has_changed().is_ok()
                    && let Some((start, deadline, data)) = &*rx.borrow()
                    && start.elapsed() < Duration::from_secs(3)
                    && clock() < *deadline
                {
                    return Ok(Json(data.clone()));
                }
                Err(StatusCode::SERVICE_UNAVAILABLE)
            }),
        );
    eprintln!("Simulation only at http://{}", listener.local_addr()?);
    axum::serve(listener, api::with_headers(app)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::miner::{Algorithm::*, ResultRow};
    use gpuharvest_core::economics::Outcome;
    const OPTIONS: Options = Options {
        monitor_port: 8787,
        port: 8788,
        tariff_milli_thb_kwh: Some(4300),
        fee_bps: 0,
    };
    const T: u64 = 100_000_000;

    fn frame(ms: u64) -> Frame {
        let now = ms / 1000;
        let sample = Sample {
            sampled_at_ms: ms,
            sequence: now,
            devices: (0..2)
                .map(|index| Card {
                    temperature_c: Some(50),
                    power_mw: Some(5000),
                    history: vec![],
                    index,
                    health: Health::Ready,
                    activity: Activity {
                        processes: Some(0),
                        ..Default::default()
                    },
                })
                .collect(),
        };
        let quote = Quote {
            nicehash_date_s: now,
            bitkub_date_s: now,
            expires_s: now + 300,
            btc_bid_satang: 100_000_000,
            femto_btc_per_gh_day: BTreeMap::from([
                (Etchash, 20_000_000_000),
                (Autolykos, 30_000_000_000),
            ]),
        };
        let reports = [Etchash, Autolykos]
            .into_iter()
            .map(|algorithm| Benchmark {
                source: Source::LolminerOffline,
                version: "test".into(),
                algorithm,
                measured_s: T / 1000,
                warmup_s: 12,
                duration_s: 11,
                samples: 5,
                devices: (0..2)
                    .map(|device| ResultRow {
                        device,
                        mean_hs: 1_000_000_000,
                        min_hs: 1_000_000_000,
                        max_hs: 1_000_000_000,
                        mean_w: 100,
                        peak_c: 55,
                        shares: None,
                    })
                    .collect(),
            })
            .collect();
        Frame {
            sample,
            quote,
            reports,
        }
    }

    #[test]
    fn owner_preempts_only_its_device_and_recovery_reprices() {
        let mut p = Planner::default();
        p.tick(Ok(frame(T)), OPTIONS, T).unwrap();
        assert_eq!(p.running[&0].0, "Autolykos");
        for (i, health) in [
            Health::External,
            Health::Hot,
            Health::Unknown,
            Health::Stale,
        ]
        .into_iter()
        .enumerate()
        {
            let ms = T + (i as u64 + 1) * 1000;
            let mut f = frame(ms);
            f.sample.devices[0].health = health;
            let view = p.tick(Ok(f), OPTIONS, ms).unwrap();
            assert_eq!(view.rows[0].decision.outcome, Outcome::Protected);
            assert!(!p.running.contains_key(&0));
            assert_eq!(p.running[&1].1, T);
        }
        assert_eq!(p.changes.len(), 3);
        assert!(p.changes[0].to.is_none());
        let mut f = frame(T + 5000);
        f.quote.femto_btc_per_gh_day.insert(Etchash, 50_000_000_000);
        let view = p.tick(Ok(f), OPTIONS, T + 5000).unwrap();
        assert_eq!(p.running[&0].0, "Etchash");
        assert_eq!(view.rows[1].decision.outcome, Outcome::MinimumDwell);
    }

    #[test]
    fn profitable_switch_waits_but_loss_and_resident_do_not() {
        let mut p = Planner::default();
        for i in 0..=600 {
            let ms = T + i * 1000;
            let mut f = frame(ms);
            if i > 0 {
                f.quote.femto_btc_per_gh_day.insert(Etchash, 50_000_000_000);
            }
            p.tick(Ok(f), OPTIONS, ms).unwrap();
            assert_eq!(
                p.running[&0].0,
                if i < 600 { "Autolykos" } else { "Etchash" }
            );
        }
        let mut f = frame(T + 601000);
        f.sample.devices[0].activity.processes = Some(1);
        f.quote.femto_btc_per_gh_day.insert(Etchash, 0);
        p.tick(Ok(f), OPTIONS, T + 601000).unwrap();
        assert!(!p.running.contains_key(&0));
        assert_eq!(p.running[&1].0, "Autolykos");
        p.tick(
            Ok(frame(T + 602000)),
            Options {
                fee_bps: 10000,
                ..OPTIONS
            },
            T + 602000,
        )
        .unwrap();
        assert!(p.running.is_empty());
    }

    #[test]
    fn invalid_inputs_release_all_and_never_resume_from_cached_decisions() {
        for n in 0..10 {
            let mut p = Planner::default();
            p.tick(Ok(frame(T)), OPTIONS, T).unwrap();
            let mut f = frame(T + 1000);
            match n {
                0 => f.sample.sampled_at_ms = T - 2000,
                1 => f.quote.expires_s = T / 1000,
                2 => f.reports[0].measured_s -= 86400,
                3 => f.reports[0].source = Source::Fixture,
                4 => f.reports[0].algorithm = Autolykos,
                5 => f.sample.devices[0].index = 1,
                6 => f.sample.sequence = 0,
                7 => {
                    f.quote.femto_btc_per_gh_day.clear();
                }
                9 => f.sample.sequence += 1,
                _ => {}
            }
            let input = if n == 8 {
                Err(anyhow::anyhow!("Disconnected"))
            } else {
                Ok(f)
            };
            assert!(p.tick(input, OPTIONS, T + 1000).is_err());
            assert!(p.running.is_empty());
            assert_eq!(p.changes.len(), 4);
            p.tick(Ok(frame(T + 2000)), OPTIONS, T + 2000).unwrap();
            assert_eq!(p.running[&0].1, T + 2000);
        }
    }

    #[tokio::test]
    async fn restores_history_and_dwell_but_never_bills_downtime() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("shadow.db");
        let options = Options {
            fee_bps: 100,
            ..OPTIONS
        };
        let mut book = ledger::Ledger::open(&path, options.monitor_port).await?;
        assert!(
            ledger::Ledger::open(&path, options.monitor_port)
                .await
                .is_err()
        );
        let mut p = book.restore(T);
        for ms in [T, T, T + 1000] {
            let v = p.tick(Ok(frame(ms)), options, ms)?;
            book.save(&mut p, Some(&v), ms).await?;
        }
        let before = book.summary();
        let report = ledger::reports(&book.pool).await?;
        assert_eq!(report["daily"]["1970-01-02"], before["total"]);
        assert_eq!(report["monthly"]["1970-01"], before["total"]);
        let t = &before["total"];
        assert_eq!(t["gpu_ms"], 2000);
        // Two 100 W devices, 30 THB/day each, 1% fees and 4.30 THB/kWh.
        for (key, value) in [
            ("kwh", 0.2 / 3600.0),
            ("gross_thb", 60.0 / 86400.0),
            ("fees_thb", 0.6 / 86400.0),
            ("energy_thb", 20.64 / 86400.0),
            ("net_thb", 38.76 / 86400.0),
        ] {
            assert!((t[key].as_f64().unwrap() - value).abs() < 1e-12);
        }
        drop(book);
        assert!(ledger::Ledger::open(&path, 9999).await.is_err());
        let mut book = ledger::Ledger::open(&path, options.monitor_port).await?;
        let now = T + 3_600_000;
        let mut p = book.restore(now);
        let mut f = frame(now);
        f.sample.devices[0].health = Health::External;
        f.quote.femto_btc_per_gh_day.insert(Etchash, 50_000_000_000);
        let v = p.tick(Ok(f), options, now)?;
        book.save(&mut p, Some(&v), now).await?;
        assert_eq!(book.recent.len(), 3);
        assert_eq!(book.summary()["total"], *t);
        assert!(!p.running.contains_key(&0));
        assert_eq!(v.rows[1].decision.outcome, Outcome::MinimumDwell);
        assert_eq!(p.running[&1].1, now - 1000);
        let error = p.tick(Err(anyhow::anyhow!("lost")), options, now + 1000);
        book.save(&mut p, error.as_ref().ok(), now + 1000).await?;
        let v = p.tick(Ok(frame(now + 2000)), options, now + 2000)?;
        book.save(&mut p, Some(&v), now + 2000).await?;
        assert_eq!(book.summary()["total"], *t);
        Ok(())
    }

    #[tokio::test]
    async fn durable_history_pages_and_atomic_failure() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("shadow.db");
        let mut book = ledger::Ledger::open(&path, OPTIONS.monitor_port).await?;
        let mut planner = Planner::default();
        for i in 0..20 {
            let ms = T + i * 1000;
            let mut f = frame(ms);
            if i % 2 == 1 {
                for d in &mut f.sample.devices {
                    d.health = Health::External;
                }
            }
            let v = planner.tick(Ok(f), OPTIONS, ms)?;
            book.save(&mut planner, Some(&v), ms).await?;
        }
        assert_eq!(book.recent.len(), 32);
        let first = ledger::history(&book.pool, i64::MAX).await?;
        assert_eq!(first.len(), 32);
        assert_eq!(
            ledger::history(&book.pool, first.last().unwrap().0)
                .await?
                .len(),
            8
        );
        let before = book.summary();
        sqlx::query("CREATE TRIGGER reject_update BEFORE UPDATE ON shadow_state_v1 BEGIN SELECT RAISE(ABORT,'failed'); END").execute(&book.pool).await?;
        let ms = T + 20000;
        let v = planner.tick(Ok(frame(ms)), OPTIONS, ms)?;
        assert!(book.save(&mut planner, Some(&v), ms).await.is_err());
        drop(book);
        let book = ledger::Ledger::open(&path, OPTIONS.monitor_port).await?;
        assert_eq!(book.summary()["total"], before["total"]);
        assert_eq!(ledger::history(&book.pool, i64::MAX).await?[0].0, 40);
        assert!(book.restore(ms).running.is_empty());
        Ok(())
    }

    #[test]
    fn schedule_preempts_dwell_and_reopens_only_for_eligible_devices() {
        let mut p = Planner::default();
        let mut rules = serde_json::to_value(Settings::default()).unwrap();
        rules["schedule"] = serde_json::json!({"enabled":true,"days": [true,true,true,true,true,true,true],"start":646,"end":647});
        rules["devices"] = serde_json::json!({"1":{"enabled":false,"minimum_net":0,"max_w":0,"off_peak_only":false}});
        p.settings = serde_json::from_value(rules).unwrap();
        let boundary = 100_020_000;
        p.tick(Ok(frame(boundary - 1000)), OPTIONS, boundary - 1000)
            .unwrap();
        assert!(p.running.contains_key(&0));
        assert!(!p.running.contains_key(&1));
        p.tick(Ok(frame(boundary)), OPTIONS, boundary).unwrap();
        assert!(p.running.is_empty());
        assert_eq!(p.changes[0].reason, "Outside schedule");
        let start = boundary + 86_400_000 - 60_000;
        let mut f = frame(start);
        for report in &mut f.reports {
            report.measured_s = start / 1000;
        }
        p.last = None;
        p.tick(Ok(f), OPTIONS, start).unwrap();
        assert!(p.running.contains_key(&0));
        assert!(!p.running.contains_key(&1));
    }

    #[test]
    fn thermal_spike_pauses_one_card_and_missing_temperature_blocks_work() {
        let mut p = Planner::default();
        for i in 0..=33 {
            let at = T + i * 1000;
            let mut f = frame(at);
            let card = &mut f.sample.devices[0];
            card.temperature_c = match i {
                0 => Some(73),
                30 => Some(66),
                32 => None,
                _ => Some(55),
            };
            card.history.push(Reading {
                at_ms: T,
                temperature_c: Some(73),
            });
            let v = p.tick(Ok(f), OPTIONS, at).unwrap();
            assert_eq!(p.running.contains_key(&0), i == 31 || i == 33);
            assert!(p.running.contains_key(&1));
            assert_eq!(v.rows[0].efficiency["Autolykos"], 10.0);
        }
    }

    #[tokio::test]
    async fn pause_survives_restart_and_rechecks_protected_devices() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pause.db");
        let book = ledger::Ledger::open(&path, OPTIONS.monitor_port).await?;
        assert!(!load_pause(&book.pool).await?);
        let mut p = Planner::default();
        p.tick(Ok(frame(T)), OPTIONS, T)?;
        assert_eq!(p.running.len(), 2);
        save_pause(&book.pool, true).await?;
        drop(book);
        let book = ledger::Ledger::open(&path, OPTIONS.monitor_port).await?;
        p.paused = load_pause(&book.pool).await?;
        p.tick(Ok(frame(T + 1000)), OPTIONS, T + 1000)?;
        assert!(p.running.is_empty());
        save_pause(&book.pool, false).await?;
        p.paused = load_pause(&book.pool).await?;
        let mut f = frame(T + 2000);
        f.sample.devices[0].health = Health::External;
        p.tick(Ok(f), OPTIONS, T + 2000)?;
        assert_eq!(p.running.len(), 1);
        assert!(p.running.contains_key(&1));
        Ok(())
    }
}
