//! Fixed loopback endpoints, normalized observations and bounded benchmark windows.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Algorithm {
    Etchash,
    Kawpow,
    Octopus,
    Autolykos,
}

impl Algorithm {
    pub fn parse(label: &str) -> Option<Self> {
        match label.to_ascii_uppercase().as_str() {
            "ETCHASH" => Some(Self::Etchash),
            "KAWPOW" => Some(Self::Kawpow),
            "OCTOPUS" => Some(Self::Octopus),
            "AUTOLYKOS" | "AUTOLYKOS2" | "AUTOLYKOSV2" => Some(Self::Autolykos),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct Rigel {
    name: String,
    version: String,
    uptime: u64,
    algorithm: String,
    devices: Vec<Worker>,
}

#[derive(Debug, Deserialize)]
struct Worker {
    id: u32,
    selected: bool,
    pci_address: String,
    state: String,
    hashrate: BTreeMap<String, f64>,
    solution_stat: BTreeMap<String, Shares>,
    monitoring_info: Sensors,
}

#[derive(Debug, Deserialize)]
struct Sensors {
    core_temperature: u16,
    power_usage: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct Shares {
    accepted: u64,
    rejected: u64,
    invalid: u64,
}

impl Shares {
    fn delta(self, previous: Self) -> Result<Self> {
        let diff = |a: u64, b| a.checked_sub(b).context("share counter reset");
        Ok(Self {
            accepted: diff(self.accepted, previous.accepted)?,
            rejected: diff(self.rejected, previous.rejected)?,
            invalid: diff(self.invalid, previous.invalid)?,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Snapshot {
    version: String,
    uptime_s: u64,
    algorithm: Algorithm,
    devices: Vec<Point>,
}

#[derive(Debug, Serialize)]
struct Point {
    device: u32,
    #[serde(skip)]
    pci: String,
    hashrate_hs: u64,
    power_mw: u32,
    temperature_c: u16,
    shares: Shares,
}

fn valid_version(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 24
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
}

fn rigel(bytes: &[u8]) -> Result<Snapshot> {
    // Never echo raw JSON. It may contain connection credentials.
    let raw: Rigel =
        serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("invalid Rigel response"))?;
    ensure!(
        raw.name.eq_ignore_ascii_case("Rigel") && valid_version(&raw.version),
        "unexpected miner"
    );
    let algorithm =
        Algorithm::parse(&raw.algorithm).context("unsupported or multi-algorithm session")?;
    let mut devices = Vec::new();
    for d in raw.devices.into_iter().filter(|d| d.selected) {
        ensure!(
            d.state == "mining" && d.hashrate.len() == 1,
            "worker inactive or ambiguous"
        );
        let speed = *d.hashrate.get(&raw.algorithm).context("missing speed")?;
        let sensors = d.monitoring_info;
        ensure!(
            (1.0..=1e13).contains(&speed)
                && (0.001..=3000.0).contains(&sensors.power_usage)
                && (1..=120).contains(&sensors.core_temperature),
            "invalid measurements"
        );
        ensure!(
            !d.pci_address.is_empty()
                && devices
                    .iter()
                    .all(|p: &Point| p.device != d.id && p.pci != d.pci_address),
            "ambiguous device identity"
        );
        devices.push(Point {
            device: d.id,
            pci: d.pci_address,
            hashrate_hs: speed.floor() as u64,
            power_mw: (sensors.power_usage * 1000.).ceil() as u32,
            temperature_c: sensors.core_temperature,
            shares: *d
                .solution_stat
                .get(&raw.algorithm)
                .context("missing shares")?,
        });
    }
    ensure!(
        (1..=64).contains(&devices.len()),
        "expected 1 to 64 selected workers"
    );
    devices.sort_by_key(|d| d.device);
    Ok(Snapshot {
        version: raw.version,
        uptime_s: raw.uptime,
        algorithm,
        devices,
    })
}

fn read(agent: &ureq::Agent, port: u16) -> Result<Snapshot> {
    ensure!(port >= 1024, "use an unprivileged Rigel API port");
    let mut response = agent.get(format!("http://127.0.0.1:{port}/stat")).call()?;
    ensure!(response.status() == 200, "unexpected miner HTTP status");
    rigel(
        &response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()?,
    )
}

pub fn inspect(port: u16) -> Result<Snapshot> {
    read(&crate::market::client(false), port)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    RigelApi,
    Fixture,
    LolminerOffline,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Benchmark {
    pub source: Source,
    pub version: String,
    pub algorithm: Algorithm,
    pub measured_s: u64,
    pub warmup_s: u32,
    pub duration_s: u32,
    pub samples: usize,
    pub devices: Vec<ResultRow>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultRow {
    pub device: u32,
    pub mean_hs: u64,
    pub min_hs: u64,
    pub max_hs: u64,
    pub mean_w: u16,
    pub peak_c: u16,
    pub shares: Option<Shares>,
}

impl Benchmark {
    pub fn validate(&self, at: u64) -> Result<()> {
        ensure!(
            valid_version(&self.version)
                && (1..=64).contains(&self.devices.len())
                && (3..=3600).contains(&self.samples)
                && self.duration_s >= 2,
            "invalid measurement window"
        );
        ensure!(
            at.checked_sub(self.measured_s)
                .is_some_and(|age| age < 86400),
            "benchmark is older than one day or from the future"
        );
        let mut seen = std::collections::BTreeSet::new();
        for d in &self.devices {
            ensure!(
                seen.insert(d.device)
                    && (1..=3000).contains(&d.mean_w)
                    && (1..75).contains(&d.peak_c)
                    && d.min_hs > 0
                    && d.min_hs <= d.mean_hs
                    && d.mean_hs <= d.max_hs
                    && d.max_hs <= 10_000_000_000_000,
                "invalid or hot benchmark"
            );
        }
        Ok(())
    }
}

fn summarize(
    points: &[Snapshot],
    source: Source,
    warmup_s: u32,
    measured_s: u64,
) -> Result<Benchmark> {
    ensure!(
        (3..=3600).contains(&points.len()),
        "expected 3 to 3600 samples"
    );
    let first = &points[0];
    let last = points.last().unwrap();
    for pair in points.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        ensure!(
            b.uptime_s
                .checked_sub(a.uptime_s)
                .is_some_and(|s| (1..=10).contains(&s))
                && a.version == b.version
                && a.algorithm == b.algorithm
                && a.devices.len() == b.devices.len(),
            "stale sample, restart or configuration change"
        );
        for (before, after) in a.devices.iter().zip(&b.devices) {
            ensure!(
                before.device == after.device && before.pci == after.pci,
                "GPU mapping changed"
            );
            after.shares.delta(before.shares)?;
        }
    }
    let mut devices = Vec::new();
    for (i, d) in first.devices.iter().enumerate() {
        let observations = points.iter().map(|s| &s.devices[i]);
        let speeds = observations.clone().map(|p| p.hashrate_hs);
        let mw: u64 = observations.clone().map(|p| u64::from(p.power_mw)).sum();
        devices.push(ResultRow {
            device: d.device,
            mean_hs: speeds.clone().sum::<u64>() / points.len() as u64,
            min_hs: speeds.clone().min().unwrap(),
            max_hs: speeds.max().unwrap(),
            mean_w: mw.div_ceil(points.len() as u64 * 1000) as u16,
            peak_c: observations.map(|p| p.temperature_c).max().unwrap(),
            shares: Some(last.devices[i].shares.delta(d.shares)?),
        });
    }
    let result = Benchmark {
        source,
        version: first.version.clone(),
        algorithm: first.algorithm,
        measured_s,
        warmup_s,
        duration_s: (last.uptime_s - first.uptime_s).try_into()?,
        samples: points.len(),
        devices,
    };
    result.validate(measured_s)?;
    Ok(result)
}

pub fn benchmark(port: u16, warmup: u32, samples: u32) -> Result<Benchmark> {
    let agent = crate::market::client(false);
    let initial = read(&agent, port)?;
    std::thread::sleep(Duration::from_secs(warmup.into()));
    let started = Instant::now();
    let mut points = Vec::new();
    for i in 0..samples {
        if i != 0 {
            std::thread::sleep(Duration::from_secs(2));
        }
        let point = read(&agent, port)?;
        ensure!(
            point.algorithm == initial.algorithm
                && point.version == initial.version
                && point.uptime_s >= initial.uptime_s
                && point.devices.iter().all(|d| d.temperature_c < 75),
            "miner changed or temperature guard reached"
        );
        points.push(point);
    }
    let report = summarize(&points, Source::RigelApi, warmup, crate::market::now())?;
    ensure!(
        started
            .elapsed()
            .as_secs()
            .abs_diff(report.duration_s.into())
            <= 3,
        "miner uptime does not match sampling clock"
    );
    Ok(report)
}

pub fn replay(bytes: &[u8]) -> Result<Benchmark> {
    let frames: Vec<serde_json::Value> = serde_json::from_slice(bytes)?;
    let samples = frames
        .iter()
        .map(|f| rigel(&serde_json::to_vec(f)?))
        .collect::<Result<Vec<_>>>()?;
    summarize(&samples, Source::Fixture, 0, crate::market::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const KAWPOW: &[u8] = include_bytes!("../../../examples/rigel-kawpow.json");
    const ETCHASH: &[u8] = include_bytes!("../../../examples/rigel-etchash.json");

    #[test]
    fn two_algorithms_use_device_identity_and_window_deltas() -> Result<()> {
        for (data, label, rate) in [
            (KAWPOW, Algorithm::Kawpow, 16_000_000),
            (ETCHASH, Algorithm::Etchash, 27_000_000),
        ] {
            let mut frames: Vec<Value> = serde_json::from_slice(data)?;
            frames[1]["devices"].as_array_mut().unwrap().reverse();
            let report = replay(&serde_json::to_vec(&frames)?)?;
            assert_eq!(report.algorithm, label);
            assert_eq!(report.duration_s, 4);
            assert_eq!(report.devices[0].mean_hs, rate);
            assert_eq!(report.devices[1].mean_w, 107);
            assert_eq!(report.devices[1].shares.unwrap().accepted, 2);
            assert_eq!(report.devices[1].shares.unwrap().rejected, 0);
            assert!(report.validate(report.measured_s + 86400).is_err());
        }
        Ok(())
    }

    #[test]
    fn incomplete_changed_and_hot_windows_fail_closed() -> Result<()> {
        for (path, value) in [
            ("/1/uptime", json!(120)),
            ("/2/uptime", json!(1000)),
            ("/1/version", json!("1.13.0")),
            ("/2/algorithm", json!("kawpow+zil")),
            ("/1/devices/0/pci_address", json!("03:0")),
            ("/1/devices/0/selected", json!(false)),
            ("/1/devices/0/id", json!(1)),
            ("/2/devices/0/state", json!("offline")),
            ("/1/devices/0/hashrate/kawpow", json!(0)),
            ("/1/devices/0/monitoring_info/core_temperature", json!(75)),
            ("/2/devices/0/solution_stat/kawpow/accepted", json!(1)),
        ] {
            let mut frames: Value = serde_json::from_slice(KAWPOW)?;
            *frames.pointer_mut(path).unwrap() = value;
            assert!(replay(&serde_json::to_vec(&frames)?).is_err(), "{path}");
        }
        Ok(())
    }

    #[test]
    fn loopback_stat_reader_ignores_secrets_and_refuses_redirects() -> Result<()> {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
        };
        let mut data: Value = serde_json::from_slice(KAWPOW)?;
        data[0]["pools"] = json!({"password":"private-string"});
        let body = data[0].to_string();
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let server = std::thread::spawn(move || {
            for code in ["200 OK", "302 Found"] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut input = BufReader::new(&stream).lines();
                assert_eq!(input.next().unwrap().unwrap(), "GET /stat HTTP/1.1");
                for line in input {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                write!(stream,"HTTP/1.1 {code}\r\nConnection: close\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        let result = serde_json::to_string(&inspect(port)?)?;
        assert!(!result.contains("private-string") && !result.contains("01:0"));
        assert!(inspect(port).is_err());
        server.join().unwrap();
        Ok(())
    }
}
