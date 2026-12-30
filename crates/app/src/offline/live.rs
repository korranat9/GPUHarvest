//! One operator-attended run. No restart, scheduler, or remote control.
use super::*;
use serde_json::{Value, json};

#[derive(clap::Args)]
pub struct Options {
    #[arg(long)]
    binary: PathBuf,
    /// Public BTC payout address only.
    #[arg(long)]
    address_file: PathBuf,
    #[arg(long)]
    gpu: u32,
    /// Physical UUID from miner-preflight.
    #[arg(long)]
    uuid: String,
    /// Exact list of reviewed resident PIDs. Empty by default.
    #[arg(long, value_delimiter = ',')]
    resident: Vec<u32>,
    #[arg(long,default_value_t=45,value_parser=clap::value_parser!(u64).range(10..=90))]
    seconds: u64,
    /// Allow real pool traffic and GPU work until stdin closes or a guard fires.
    #[arg(long)]
    pub execute: bool,
}

fn reviewed(base: &Sample, uuid: &str, allowed: &[u32]) -> Result<()> {
    ensure!(base.uuid == uuid, "GPU identity mismatch");
    ensure!(
        base.clients.keys().copied().collect::<BTreeSet<_>>() == allowed.iter().copied().collect(),
        "unexpected resident clients"
    );
    let reasons = base.blockers("AUTOLYKOS2", true);
    ensure!(reasons.is_empty(), "GPU blocked: {reasons:?}");
    Ok(())
}

fn owner_arrived(base: &Sample, now: &Sample, worker: (u32, u64)) -> bool {
    now.clients.get(&worker.0) == Some(&worker.1)
        && now
            .clients
            .keys()
            .any(|pid| *pid != worker.0 && !base.clients.contains_key(pid))
}

pub fn run(opts: Options) -> Result<Value> {
    let state = State::local()?;
    let _lock = state.acquire()?;
    let address = crate::pool::address(&opts.address_file)?;
    let bytes = crate::binary::verified(&opts.binary)?;
    let nvml = Nvml::init()?;
    let base = read(&nvml, opts.gpu)?;
    reviewed(&base, &opts.uuid, &opts.resident)?;
    if !opts.execute {
        return Ok(
            json!({"executed":false,"gpu":opts.gpu,"seconds":opts.seconds,"verified_sha256":DIGEST}),
        );
    }
    let dir = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let path = dir.path().join("lolMiner");
    fs::write(&path, bytes)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o500))?;
    let mut log = tempfile::tempfile()?;
    let mut cmd = isolated(&path, &base, true);
    cmd.args([
        "--algo",
        "AUTOLYKOS2",
        "--pool",
        "asia-erg.2miners.com:18888",
        "--tls",
        "1",
        "--user",
        &format!("{address}.harvest{}", opts.gpu),
    ])
    .stdout(log.try_clone()?)
    .stderr(log.try_clone()?);
    for _ in 0..4 {
        sleep(POLL);
        let now = read(&nvml, opts.gpu)?;
        base.matches(&now)?;
        reviewed(&now, &opts.uuid, &opts.resident)?;
        state.check_enabled()?;
    }
    let budget = Duration::from_secs(opts.seconds);
    let start = Instant::now();
    let mut seen = None;
    let mut previous = base.temp;
    let mut peak = base.temp;
    let mut energy = 0u64;
    let mut last = start;
    let mut detected = None;
    let result = supervise(
        Worker(cmd.spawn()?),
        budget + Duration::from_secs(1),
        Some(Box::new(std::io::stdin())),
        |root, stopped| {
            while start.elapsed() < budget {
                ensure!(!stopped.load(Ordering::Acquire), "watchdog stopped");
                state.check_enabled()?;
                let now = read(&nvml, opts.gpu)?;
                if seen.is_some_and(|id| owner_arrived(&base, &now, id)) {
                    detected = Some(Instant::now());
                    return Ok("new_client");
                }
                let id = check_worker(&base, &now, root, previous, seen)?;
                previous = now.temp;
                peak = peak.max(now.temp);
                if let Some(id) = id {
                    seen = Some(id)
                } else {
                    ensure!(
                        seen.is_none() && start.elapsed() < Duration::from_secs(15),
                        "missing miner context"
                    );
                }
                let tick = Instant::now();
                energy += u64::from(now.power) * tick.duration_since(last).as_millis() as u64;
                last = tick;
                sleep(Duration::from_millis(100));
            }
            Ok("time_limit")
        },
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let now = read(&nvml, opts.gpu)?;
        base.matches(&now)?;
        if seen.map_or(now.compute == base.compute, |(pid, ticks)| {
            now.clients.get(&pid) != Some(&ticks)
        }) {
            break;
        }
        ensure!(Instant::now() < deadline, "miner release unconfirmed");
        sleep(Duration::from_millis(50));
    }
    let release = detected.map(|t| t.elapsed().as_millis());
    log.rewind()?;
    let mut bytes = Vec::new();
    log.take(MIB).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let connected =
        text.contains("Connected to: asia-erg.2miners.com") || text.contains("New job received:");
    let speeds: Vec<f64> = text
        .lines()
        .filter_map(|s| {
            s.split_once("Average speed (")
                .and_then(|(_, r)| r.split_once("): "))
                .and_then(|(_, v)| v.split_whitespace().next()?.parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
        })
        .collect();
    let reason = result?;
    ensure!(connected && seen.is_some(), "no confirmed pool session");
    Ok(
        json!({"gpu":opts.gpu,"stop":reason,"elapsed_ms":start.elapsed().as_millis(),"release_ms":release,"connected":connected,"positive_speed_samples":speeds.len(),"last_mh_s":speeds.last(),"peak_c":peak,"board_wh":energy as f64/3.6e9,"shares":crate::shares::summarize(bytes.as_slice())?}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resident_list_and_new_client_are_distinct() {
        let mut base = super::super::tests::idle();
        base.clients.insert(42, 100);
        assert!(reviewed(&base, &base.uuid, &[]).is_err());
        assert!(reviewed(&base, "wrong", &[42]).is_err());
        assert!(reviewed(&base, &base.uuid, &[42]).is_ok());
        let mut now = base.clone();
        now.clients.insert(9, 10);
        assert!(!owner_arrived(&base, &now, (9, 10)));
        now.clients.insert(12, 15);
        assert!(owner_arrived(&base, &now, (9, 10)));
    }
}
