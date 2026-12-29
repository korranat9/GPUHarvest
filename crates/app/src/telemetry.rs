//! Read-only sampling. The hardware thread never receives commands from HTTP.
use anyhow::{Result, ensure};
use gpuharvest_core::Health;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    time::{Duration, Instant},
};
use tokio::sync::watch;

pub mod setup;

#[cfg(target_os = "linux")]
mod nvidia;
#[cfg(target_os = "linux")]
pub use nvidia::start;

const STALE: Duration = Duration::from_secs(3);
const HISTORY: usize = 60;

#[derive(Clone, Debug, Default, Serialize)]
struct Metrics {
    memory_total_mib: Option<u64>,
    memory_used_mib: Option<u64>,
    gpu_percent: Option<u32>,
    memory_percent: Option<u32>,
    encoder_percent: Option<u32>,
    decoder_percent: Option<u32>,
    temperature_c: Option<u32>,
    power_mw: Option<u32>,
    power_limit_mw: Option<u32>,
    fan_percent: Option<u32>,
    compute_processes: Option<usize>,
    graphics_processes: Option<usize>,
    processes: Option<usize>,
}

struct Reading {
    uuid: String,
    index: u32,
    model: String,
    metrics: Metrics,
}

#[derive(Clone, Debug, Serialize)]
struct Card {
    index: u32,
    model: String,
    health: Health,
    #[serde(flatten)]
    metrics: Metrics,
    history: VecDeque<Point>,
}

#[derive(Clone, Debug, Serialize)]
struct Point {
    at_ms: u64,
    memory_used_mib: Option<u64>,
    power_mw: Option<u32>,
    gpu_percent: Option<u32>,
    temperature_c: Option<u32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Sample {
    sequence: u64,
    sampled_at_ms: u64,
    driver: String,
    devices: Vec<Card>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trial: Option<crate::trial_state::View>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trial_unavailable: Option<bool>,
}

#[derive(Default)]
struct Track {
    hot: bool,
    history: VecDeque<Point>,
}

impl Track {
    fn assess(&mut self, m: &Metrics) -> Health {
        match m.temperature_c {
            Some(75..) => self.hot = true,
            Some(..=65) => self.hot = false,
            _ => {}
        }
        if self.hot {
            return Health::Hot;
        }
        if [m.processes, m.compute_processes, m.graphics_processes]
            .into_iter()
            .flatten()
            .any(|count| count > 0)
            || [
                m.gpu_percent,
                m.memory_percent,
                m.encoder_percent,
                m.decoder_percent,
            ]
            .into_iter()
            .flatten()
            .any(|usage| usage > 0)
        {
            return Health::External;
        }
        let complete = m.processes.is_some()
            && m.temperature_c.is_some()
            && m.gpu_percent.is_some()
            && m.memory_percent.is_some()
            && m.encoder_percent.is_some()
            && m.decoder_percent.is_some()
            && matches!((m.power_mw,m.power_limit_mw), (Some(draw),Some(limit)) if limit>0 && draw<=limit)
            && matches!((m.memory_used_mib,m.memory_total_mib), (Some(used),Some(total)) if total>0 && used<=total);
        if complete {
            Health::Ready
        } else {
            Health::Unknown
        }
    }
}

#[derive(Default)]
struct Fleet {
    tracks: BTreeMap<String, Track>,
    sequence: u64,
}

impl Fleet {
    fn update(&mut self, readings: Vec<Reading>, driver: String, at_ms: u64) -> Result<Sample> {
        let ids: BTreeSet<_> = readings.iter().map(|r| &r.uuid).collect();
        ensure!(
            !ids.is_empty() && ids.len() == readings.len() && ids.iter().all(|s| !s.is_empty()),
            "invalid GPU inventory"
        );
        // Fail closed on loss, replacement or partial discovery. Never move history by index.
        ensure!(
            self.tracks.is_empty() || ids.iter().copied().eq(self.tracks.keys()),
            "GPU inventory changed"
        );
        let mut devices = Vec::new();
        for reading in readings {
            let track = self.tracks.entry(reading.uuid).or_default();
            let metrics = reading.metrics;
            let health = track.assess(&metrics);
            if track.history.len() == HISTORY {
                track.history.pop_front();
            }
            track.history.push_back(Point {
                at_ms,
                memory_used_mib: metrics.memory_used_mib,
                power_mw: metrics.power_mw,
                gpu_percent: metrics.gpu_percent,
                temperature_c: metrics.temperature_c,
            });
            devices.push(Card {
                index: reading.index,
                model: reading.model,
                metrics,
                health,
                history: track.history.clone(),
            });
        }
        self.sequence += 1;
        Ok(Sample {
            sequence: self.sequence,
            sampled_at_ms: at_ms,
            driver,
            devices,
            trial: None,
            trial_unavailable: None,
        })
    }
}

#[derive(Clone)]
pub struct Feed(watch::Receiver<Option<(Instant, Sample)>>);

impl Feed {
    pub fn latest(&self) -> Option<Sample> {
        if self.0.has_changed().is_err() {
            return None;
        }
        self.0
            .borrow()
            .as_ref()
            .filter(|(at, _)| at.elapsed() < STALE)
            .map(|(_, s)| s.clone())
    }
}

#[cfg(target_os = "linux")]
fn collect(
    trial: Option<crate::trial_state::storage::State>,
    mut read: impl FnMut() -> Result<(Vec<Reading>, String)> + Send + 'static,
) -> Feed {
    let (tx, rx) = watch::channel(None);
    std::thread::spawn(move || {
        let mut fleet = Fleet::default();
        while !tx.is_closed() {
            let start = Instant::now();
            let at_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let sample = read().and_then(|(rows, driver)| {
                ensure!(start.elapsed() < STALE, "slow hardware scan");
                let mut sample = fleet.update(rows, driver, at_ms)?;
                if let Some(state) = &trial {
                    match state.read() {
                        Ok(view) => sample.trial = Some(view),
                        Err(_) => sample.trial_unavailable = Some(true),
                    }
                }
                Ok(sample)
            });
            let value = match sample {
                Ok(sample) if start.elapsed() < STALE => Some((start, sample)),
                _ => {
                    for track in fleet.tracks.values_mut() {
                        track.history.clear();
                    }
                    None
                }
            };
            tx.send_replace(value);
            std::thread::sleep(Duration::from_secs(1).saturating_sub(start.elapsed()));
        }
    });
    Feed(rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    fn gpu(id: &str, index: u32) -> Reading {
        Reading {
            uuid: id.into(),
            index,
            model: "Test GPU".into(),
            metrics: Metrics {
                memory_total_mib: Some(16384),
                memory_used_mib: Some(100),
                gpu_percent: Some(0),
                memory_percent: Some(0),
                encoder_percent: Some(0),
                decoder_percent: Some(0),
                temperature_c: Some(50),
                power_mw: Some(5000),
                power_limit_mw: Some(150000),
                processes: Some(0),
                compute_processes: Some(0),
                graphics_processes: Some(0),
                fan_percent: None,
            },
        }
    }

    #[test]
    fn low_utilization_cannot_override_external_or_missing_observations() {
        let mut track = Track::default();
        let mut metrics = gpu("a", 0).metrics;
        assert_eq!(track.assess(&metrics), Health::Ready);
        metrics.processes = Some(1);
        assert_eq!(track.assess(&metrics), Health::External);
        metrics.processes = None;
        assert_eq!(track.assess(&metrics), Health::Unknown);
        metrics.graphics_processes = Some(1);
        assert_eq!(track.assess(&metrics), Health::External);
        metrics = gpu("a", 0).metrics;
        metrics.encoder_percent = Some(1);
        assert_eq!(track.assess(&metrics), Health::External);
        metrics.encoder_percent = None;
        assert_eq!(track.assess(&metrics), Health::Unknown);
        metrics = gpu("a", 0).metrics;
        metrics.power_mw = Some(150001);
        assert_eq!(track.assess(&metrics), Health::Unknown);
    }

    #[test]
    fn thermal_guard_survives_missing_data_and_index_reordering() -> Result<()> {
        let mut fleet = Fleet::default();
        let mut first = gpu("a", 0);
        first.metrics.temperature_c = Some(75);
        fleet.update(vec![first, gpu("b", 1)], "test".into(), 0)?;
        for (i, temp) in [None, Some(66), Some(65)].into_iter().enumerate() {
            let mut a = gpu("a", 1);
            a.metrics.temperature_c = temp;
            let sample = fleet.update(vec![gpu("b", 0), a], "test".into(), i as u64 + 1)?;
            assert_eq!(sample.devices[0].health, Health::Ready);
            assert_eq!(sample.devices[1].history[0].temperature_c, Some(75));
            assert_eq!(
                sample.devices[1].health,
                if temp == Some(65) {
                    Health::Ready
                } else {
                    Health::Hot
                }
            );
        }
        Ok(())
    }

    #[test]
    fn inventory_and_history_are_bounded() -> Result<()> {
        let mut fleet = Fleet::default();
        for time in 0..80 {
            fleet.update(vec![gpu("a", 0), gpu("b", 1)], "test".into(), time)?;
        }
        assert_eq!(fleet.tracks["a"].history.len(), 60);
        for input in [
            vec![],
            vec![gpu("a", 0)],
            vec![gpu("a", 0), gpu("a", 1)],
            vec![gpu("a", 0), gpu("c", 1)],
        ] {
            assert!(fleet.update(input, "test".into(), 90).is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn telemetry_is_local_redacted_and_expires_even_on_stalled_sampler() -> Result<()> {
        let (tx, rx) = watch::channel(None);
        let app = crate::api::monitor_router(Feed(rx), Default::default());
        let sample = Fleet::default().update(vec![gpu("private-uuid", 0)], "test".into(), 100)?;
        for (host, key, age, status) in [
            ("remote.example", "monitor", 0, 403),
            ("localhost", "", 0, 403),
            ("127.0.0.1:8787", "monitor", 0, 200),
            ("localhost", "monitor", 3, 503),
        ] {
            tx.send_replace(Some((
                Instant::now() - Duration::from_secs(age),
                sample.clone(),
            )));
            let req = Request::get("/api/v1/telemetry")
                .header("host", host)
                .header("x-gpuharvest", key)
                .body(Body::empty())?;
            let response = app.clone().oneshot(req).await?;
            assert_eq!(response.status(), status);
            assert_eq!(response.headers()["cache-control"], "no-store");
            let json = String::from_utf8(to_bytes(response.into_body(), 8192).await?.to_vec())?;
            assert!(!json.contains("private-uuid"));
            assert_eq!(json.contains("Test GPU"), status == 200);
        }
        tx.send_replace(Some((Instant::now(), sample)));
        drop(tx);
        let req = Request::get("/api/v1/telemetry")
            .header("host", "localhost")
            .header("x-gpuharvest", "monitor")
            .body(Body::empty())?;
        assert_eq!(app.oneshot(req).await?.status(), 503);
        Ok(())
    }
}
