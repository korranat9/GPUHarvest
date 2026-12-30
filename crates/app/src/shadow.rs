//! Read-only observation and volatile, simulated assignments. No executor.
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
    #[arg(long,default_value_t=4300,value_parser=clap::value_parser!(u32).range(..=1000000))]
    tariff_milli_thb_kwh: u32,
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
    processes: Option<usize>,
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
fn observe(agent: &ureq::Agent, port: u16) -> Result<Frame> {
    Ok(Frame {
        reports: read(agent, port, "market/reports", "market").context("Reports unavailable")?,
        quote: read(agent, port, "market", "market").context("Market unavailable")?,
        sample: read(agent, port, "telemetry", "monitor").context("Telemetry unavailable")?,
    })
}

#[derive(Serialize)]
struct Row {
    index: u32,
    health: Health,
    decision: Decision,
}
#[derive(Serialize)]
struct View {
    sequence: u64,
    sampled_at_ms: u64,
    valid_until_ms: u64,
    quote: Quote,
    rows: Vec<Row>,
}
#[derive(Serialize, Clone)]
struct Change {
    at_ms: u64,
    device: u32,
    from: Option<String>,
    to: Option<String>,
    reason: String,
}
#[derive(Default)]
struct Planner {
    running: BTreeMap<u32, (String, u64)>,
    last: Option<(u64, u64)>,
    changes: VecDeque<Change>,
}

impl Planner {
    fn plan(&self, frame: Frame, options: Options, ms: u64) -> Result<View> {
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
            let health = match (card.health, card.processes) {
                (Health::Ready, None) => Health::Unknown,
                (Health::Ready, Some(1..)) => Health::External,
                (h, _) => h,
            };
            ensure!(
                inventory.insert(card.index, health).is_none(),
                "Ambiguous inventory"
            );
        }
        ensure!(
            !inventory.is_empty() && (1..=16).contains(&reports.len()),
            "Missing inventory or reports"
        );
        let mut profiles = BTreeMap::<u32, Vec<Profile>>::new();
        let mut seen = BTreeSet::new();
        let Options {
            tariff_milli_thb_kwh,
            fee_bps,
            ..
        } = options;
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
            for p in projections {
                ensure!(
                    inventory.contains_key(&p.device) && seen.insert((p.device, algorithm)),
                    "Unmapped or duplicate benchmark"
                );
                profiles.entry(p.device).or_default().push(p.profile);
            }
        }
        let mut rows = Vec::new();
        for (id, health) in inventory {
            let choices = profiles.remove(&id).unwrap_or_default();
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
            let mut decisions = Scenario {
                devices: vec![device],
                tariff_milli_thb_kwh,
                quote_age_s: now.saturating_sub(quote.nicehash_date_s.min(quote.bitkub_date_s))
                    as u32,
                paused: false,
            }
            .evaluate()
            .map_err(anyhow::Error::msg)?;
            rows.push(Row {
                index: id,
                health,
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
                reasons.insert(id, format!("{:?} / {:?}", row.health, row.decision.outcome));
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
                self.changes.truncate(32);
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

pub async fn serve(options: Options) -> Result<()> {
    ensure!(
        options.port != options.monitor_port,
        "choose a separate dashboard port"
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", options.port)).await?;
    let (tx, rx) = tokio::sync::watch::channel(None);
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_millis(600)))
            .build()
            .into();
        let mut planner = Planner::default();
        while !tx.is_closed() {
            let start = Instant::now();
            let frame = observe(&agent, options.monitor_port);
            let now = clock();
            let result = planner.tick(frame, options, now);
            let deadline = result.as_ref().map_or(now + 3000, |v| v.valid_until_ms);
            let data = serde_json::json!({
                "mode":"simulation",
                "tariff_milli_thb_kwh":options.tariff_milli_thb_kwh,
                "fee_bps":options.fee_bps,
                "view":result.as_ref().ok(),
                "error":result.as_ref().err().map(ToString::to_string),
                "changes":planner.changes
            });
            if tx.send(Some((start, deadline, data))).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500).saturating_sub(start.elapsed()));
        }
    });
    let app = Router::new()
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
        tariff_milli_thb_kwh: 4300,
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
                    index,
                    health: Health::Ready,
                    processes: Some(0),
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
        f.sample.devices[0].processes = Some(1);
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
}
