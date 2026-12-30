//! Pinned worker supervision. Pool access requires a separate build feature.
#[cfg(feature = "live-trial")]
pub mod live;
use crate::binary::DIGEST;
use crate::{
    miner::{Algorithm, Benchmark, ResultRow, Source},
    trial_state::storage::State,
};
use anyhow::{Context, Result, ensure};
use nvml_wrapper::{
    Nvml,
    enum_wrappers::device::{ComputeMode, TemperatureSensor},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Seek},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::sleep,
    time::{Duration, Instant},
};

const WARMUP: u64 = 12;
const MIB: u64 = 1 << 20;
const POLL: Duration = Duration::from_millis(250);

#[derive(clap::Args)]
pub struct Options {
    /// Path to the original lolMiner 1.98a Linux x86-64 executable.
    #[arg(long)]
    binary: PathBuf,
    /// Physical NVML index, checked against the GPU UUID and device minor.
    #[arg(long)]
    gpu: u32,
    #[arg(long, value_parser = ["AUTOLYKOS2", "ETCHASH"])]
    algorithm: String,
    /// Bound total worker lifetime including initialization.
    #[arg(long,default_value_t=23,value_parser=clap::value_parser!(u64).range(21..=30))]
    seconds: u64,
    /// Allow idle resident clients while monitoring their original contexts.
    #[arg(long)]
    allow_resident: bool,
    /// Stop the worker when the controller closes standard input.
    #[arg(long)]
    stop_on_eof: bool,
    /// Start the offline benchmark in a private network namespace.
    #[arg(long)]
    pub execute: bool,
}

#[derive(Clone)]
struct Sample {
    clients: BTreeMap<u32, u64>,
    started: Instant,
    uuid: String,
    minor: u32,
    limit: u32,
    free: u64,
    compute: BTreeSet<u32>,
    graphics: BTreeSet<u32>,
    power: u32,
    temp: u32,
    busy: bool,
}

fn read(nvml: &Nvml, gpu: u32) -> Result<Sample> {
    let started = Instant::now();
    let d = nvml.device_by_index(gpu)?;
    ensure!(
        d.compute_mode()? == ComputeMode::Default,
        "unsupported compute mode"
    );
    let u = d.utilization_rates()?;
    ensure!(
        d.encoder_utilization()?.utilization == 0 && d.decoder_utilization()?.utilization == 0,
        "video engines active"
    );
    let mut sample = Sample {
        clients: BTreeMap::new(),
        started,
        uuid: d.uuid()?,
        minor: d.minor_number()?,
        limit: d.power_management_limit()?,
        free: d.memory_info()?.free,
        compute: d
            .running_compute_processes()?
            .iter()
            .map(|p| p.pid)
            .collect(),
        graphics: d
            .running_graphics_processes()?
            .iter()
            .map(|p| p.pid)
            .collect(),
        power: d.power_usage()?,
        temp: d.temperature(TemperatureSensor::Gpu)?,
        busy: u.gpu > 5 || u.memory > 5,
    };
    for &pid in sample.compute.union(&sample.graphics) {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
        sample.clients.insert(pid, start_ticks(&stat)?);
    }
    ensure!(
        started.elapsed() < Duration::from_secs(1),
        "stale GPU telemetry"
    );
    Ok(sample)
}

// comm may contain whitespace and closing parentheses. Field 22 is starttime.
fn start_ticks(stat: &str) -> Result<u64> {
    Ok(stat
        .rsplit_once(')')
        .context("missing process name")?
        .1
        .split_whitespace()
        .nth(19)
        .context("missing process start time")?
        .parse()?)
}

fn required_mib(algorithm: &str) -> u64 {
    if algorithm == "AUTOLYKOS2" {
        15000
    } else {
        8192
    }
}

pub fn preflight(gpu: u32, algorithm: &str) -> Result<serde_json::Value> {
    let nvml = Nvml::init()?;
    let base = read(&nvml, gpu)?;
    let mut reasons = BTreeSet::new();
    reasons.extend(base.blockers(algorithm, false));
    let mut now = base.clone();
    for _ in 0..4 {
        sleep(POLL);
        now = read(&nvml, gpu)?;
        if base.matches(&now).is_err() || base.compute != now.compute || now.free < base.free {
            reasons.insert("baseline_changed");
        }
        reasons.extend(now.blockers(algorithm, false));
    }
    Ok(
        serde_json::json!({"gpu":gpu,"uuid":now.uuid,"algorithm":algorithm,"ready":reasons.is_empty(),"blockers":reasons,
            "sample_age_ms":now.started.elapsed().as_millis(),"free_mib":now.free/MIB,"required_mib":required_mib(algorithm),
            "temperature_c":now.temp,"start_below_c":60,"headroom_c":60_i64-i64::from(now.temp),
            "compute_pids":now.compute,"graphics_pids":now.graphics,"start_ticks":now.clients,"power_limit_mw":now.limit,"executed":false}),
    )
}

impl Sample {
    fn blockers(&self, algorithm: &str, allow_resident: bool) -> Vec<&'static str> {
        let mut reasons = Vec::new();
        if !allow_resident && !self.clients.is_empty() {
            reasons.push("resident_clients");
        }
        if self.busy {
            reasons.push("busy");
        }
        if self.temp >= 60 {
            reasons.push("temperature");
        }
        if self.free < required_mib(algorithm) * MIB {
            reasons.push("memory");
        }
        reasons
    }
    fn matches(&self, now: &Self) -> Result<()> {
        ensure!(
            self.uuid == now.uuid && self.minor == now.minor && self.limit == now.limit,
            "device or power limit changed"
        );
        ensure!(
            self.graphics == now.graphics
                && self.compute.is_subset(&now.compute)
                && self
                    .clients
                    .iter()
                    .all(|(pid, ticks)| now.clients.get(pid) == Some(ticks)),
            "resident GPU clients changed"
        );
        Ok(())
    }
}

fn sandbox(binary: &Path, base: &Sample, algorithm: &str) -> Command {
    let mut cmd = isolated(binary, base, false);
    cmd.args(["--benchepoch", "440", "--benchmark", algorithm]);
    cmd
}
fn isolated(binary: &Path, base: &Sample, network: bool) -> Command {
    let device = format!("/dev/nvidia{}", base.minor);
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.env_clear().args(["--unshare-all"]);
    if network {
        cmd.arg("--share-net");
        for path in [
            "/etc/resolv.conf",
            "/etc/hosts",
            "/etc/nsswitch.conf",
            "/etc/ssl/certs",
        ] {
            cmd.args(["--ro-bind", path, path]);
        }
    }
    cmd.args([
        "--new-session",
        "--die-with-parent",
        "--cap-drop",
        "ALL",
        "--clearenv",
        "--ro-bind",
        "/usr/lib",
        "/usr/lib",
        "--ro-bind",
        "/usr/lib64",
        "/usr/lib64",
        "--symlink",
        "/usr/lib",
        "/lib",
        "--symlink",
        "/usr/lib64",
        "/lib64",
        "--ro-bind",
        "/etc/ld.so.cache",
        "/etc/ld.so.cache",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--chdir",
        "/tmp",
        "--setenv",
        "HOME",
        "/tmp",
        "--setenv",
        "CUDA_CACHE_DISABLE",
        "1",
        "--ro-bind",
        "/sys/bus/pci",
        "/sys/bus/pci",
        "--ro-bind",
        "/sys/devices",
        "/sys/devices",
        "--dev-bind",
        "/dev/nvidiactl",
        "/dev/nvidiactl",
        "--dev-bind",
        "/dev/nvidia-uvm",
        "/dev/nvidia-uvm",
        "--dev-bind",
        &device,
        &device,
        "--setenv",
        "CUDA_VISIBLE_DEVICES",
        &base.uuid,
        "--ro-bind",
    ])
    .arg(binary)
    .args([
        "/miner",
        "/miner",
        "--nocolor",
        "1",
        "--no-oc-reset",
        "1",
        "--no-cl",
        "1",
        "--watchdog",
        "off",
        "--devices",
        "0",
        "--apiport",
        "0",
        "--shortstats",
        "2",
        "--longstats",
        "60",
    ])
    .stdin(Stdio::null());
    cmd
}

struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

enum Stop {
    Finished,
    Disconnected,
}

// A blocked stdin reader can retain another sender during unwinding.
struct Finish(std::sync::mpsc::Sender<Stop>);
impl Drop for Finish {
    fn drop(&mut self) {
        let _ = self.0.send(Stop::Finished);
    }
}

type Controller = Option<Box<dyn Read + Send>>;

// The watchdog owns the worker even while the observation thread is in NVML.
// The optional reader lives for at most this one-shot CLI process.
fn supervise<T>(
    worker: Worker,
    budget: Duration,
    controller: Controller,
    observe: impl FnOnce(u32, &AtomicBool) -> Result<T>,
) -> Result<T> {
    let pid = worker.0.id();
    let (stop, done) = std::sync::mpsc::channel::<Stop>();
    let stopped = Arc::new(AtomicBool::new(false));
    let notify = stopped.clone();
    let watchdog = std::thread::spawn(move || {
        let reason = done.recv_timeout(budget);
        notify.store(true, Ordering::Release);
        drop(worker);
        reason
    });
    let finish = Finish(stop);
    if let Some(mut input) = controller {
        let signal = finish.0.clone();
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut input, &mut std::io::sink());
            let _ = signal.send(Stop::Disconnected);
        });
    }
    let result = observe(pid, &stopped);
    drop(finish);
    match watchdog
        .join()
        .map_err(|_| anyhow::anyhow!("benchmark watchdog failed"))?
    {
        Ok(Stop::Finished) => result,
        Ok(Stop::Disconnected) => anyhow::bail!("controller disconnected"),
        Err(_) => anyhow::bail!("benchmark watchdog deadline exceeded"),
    }
}

// The NVML process must belong to our live Bubblewrap subtree. Its ID is
// evidence only. Cleanup uses the supervisor handle exclusively.
fn owned(mut pid: u32, parent: u32) -> Result<bool> {
    for _ in 0..5 {
        if pid == parent {
            return Ok(true);
        }
        if pid <= 1 {
            break;
        }
        let status = fs::read_to_string(format!("/proc/{pid}/status"))?;
        pid = status
            .lines()
            .find_map(|s| s.strip_prefix("PPid:"))
            .context("missing parent")?
            .trim()
            .parse()?;
    }
    Ok(false)
}

fn rapid_rise(previous: u32, current: u32) -> bool {
    current >= 67 && current.saturating_sub(previous) >= 3
}

fn check_worker(
    base: &Sample,
    now: &Sample,
    supervisor: u32,
    previous_temp: u32,
    seen: Option<(u32, u64)>,
) -> Result<Option<(u32, u64)>> {
    ensure!(
        now.started.elapsed() < Duration::from_secs(1),
        "stale GPU telemetry"
    );
    base.matches(&now)?;
    ensure!(
        now.temp < 72 && now.free > 2048 * MIB,
        "temperature or memory guard reached"
    );
    ensure!(
        !rapid_rise(previous_temp, now.temp),
        "temperature rising quickly near the thermal limit"
    );

    let mut other = now.compute.difference(&base.compute);
    let Some(&pid) = other.next() else {
        return Ok(None);
    };
    let ticks = *now.clients.get(&pid).context("missing worker identity")?;
    ensure!(
        other.next().is_none()
            && owned(pid, supervisor)?
            && seen.is_none_or(|id| id == (pid, ticks)),
        "unknown compute client"
    );
    Ok(Some((pid, ticks)))
}

fn monitor(
    supervisor: u32,
    stopped: &AtomicBool,
    state: &State,
    nvml: &Nvml,
    base: &Sample,
    opts: &Options,
) -> Result<Vec<(u32, u32)>> {
    let start = Instant::now();
    let mut power = Vec::new();
    let mut previous_temp = base.temp;
    let mut seen = None;
    while start.elapsed() < Duration::from_secs(opts.seconds) {
        ensure!(!stopped.load(Ordering::Acquire), "supervisor stopped");
        state.check_enabled()?;

        let t = Instant::now();
        let now = read(nvml, opts.gpu)?;
        let worker = check_worker(base, &now, supervisor, previous_temp, seen)?;
        previous_temp = now.temp;
        if let Some(identity) = worker {
            seen = Some(identity);
            if start.elapsed() >= Duration::from_secs(WARMUP) {
                power.push((now.power, now.temp));
            }
        } else {
            ensure!(
                seen.is_none() && start.elapsed() < Duration::from_secs(8),
                "missing CUDA context"
            );
        }
        ensure!(t.elapsed() < Duration::from_secs(1), "stale telemetry");
        sleep(POLL);
    }
    ensure!(power.len() >= 24, "too few power samples");
    Ok(power)
}

pub fn run(opts: Options) -> Result<serde_json::Value> {
    let state = State::local()?;
    let _lock = state.acquire()?;
    let bytes = crate::binary::verified(&opts.binary)?;
    ensure!(Path::new("/usr/bin/bwrap").is_file(), "Bubblewrap required");
    let nvml = Nvml::init()?;
    let base = read(&nvml, opts.gpu)?;
    let reasons = base.blockers(&opts.algorithm, opts.allow_resident);
    ensure!(reasons.is_empty(), "GPU blocked: {reasons:?}");
    if !opts.execute {
        return Ok(
            serde_json::json!({"verified_sha256":DIGEST,"gpu":opts.gpu,"algorithm":opts.algorithm,"executed":false}),
        );
    }
    let dir = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let path = dir.path().join("lolMiner");
    fs::write(&path, bytes)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o500))?;
    let mut log = tempfile::tempfile()?;
    let mut cmd = sandbox(&path, &base, &opts.algorithm);
    cmd.stdout(log.try_clone()?).stderr(log.try_clone()?);
    for _ in 0..4 {
        sleep(POLL);
        state.check_enabled()?;
        let now = read(&nvml, opts.gpu)?;
        base.matches(&now)?;
        ensure!(
            !now.busy && now.temp < 60 && now.compute == base.compute && now.free >= base.free,
            "unstable baseline"
        );
    }
    state.check_enabled()?;
    let controller: Controller = if opts.stop_on_eof {
        Some(Box::new(std::io::stdin()))
    } else {
        None
    };
    let worker = Worker(cmd.spawn()?);
    let result = supervise(
        worker,
        Duration::from_secs(opts.seconds + 2),
        controller,
        |pid, stopped| monitor(pid, stopped, &state, &nvml, &base, &opts),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let now = read(&nvml, opts.gpu)?;
        base.matches(&now)?;
        if now.compute == base.compute && now.free >= base.free {
            break;
        }
        ensure!(Instant::now() < deadline, "GPU release unconfirmed");
        sleep(POLL);
    }
    let power = result?;
    log.rewind()?;
    let mut text = String::new();
    log.take(MIB).read_to_string(&mut text)?;
    let algorithm = Algorithm::parse(&opts.algorithm).context("unsupported algorithm")?;
    let speeds = speeds(&text, algorithm)?;
    let mw = power.iter().map(|p| u64::from(p.0)).sum::<u64>();
    let report = Benchmark {
        source: Source::LolminerOffline,
        version: "1.98a".to_owned(),
        algorithm,
        measured_s: crate::market::now(),
        warmup_s: WARMUP as u32,
        duration_s: (opts.seconds - WARMUP) as u32,
        samples: speeds.len(),
        devices: vec![ResultRow {
            device: opts.gpu,
            mean_hs: speeds.iter().sum::<u64>() / speeds.len() as u64,
            min_hs: *speeds.iter().min().unwrap(),
            max_hs: *speeds.iter().max().unwrap(),
            mean_w: mw.div_ceil(power.len() as u64 * 1000).try_into()?,
            peak_c: power.iter().map(|p| p.1).max().unwrap().try_into()?,
            shares: None,
        }],
    };
    report.validate(report.measured_s)?;
    Ok(serde_json::to_value(report)?)
}

fn speeds(text: &str, algorithm: Algorithm) -> Result<Vec<u64>> {
    let marker = match algorithm {
        Algorithm::Etchash => "ETCHash: 220",
        Algorithm::Autolykos => "Autolykos V2 epoch 440",
        _ => anyhow::bail!("unsupported benchmark"),
    };
    ensure!(
        text.contains("Start Benchmark...")
            && text.contains(marker)
            && text.contains("Number of Cuda supported GPUs: 1 "),
        "unexpected device or benchmark output"
    );
    // The pinned version prints an average every two seconds. The first six
    // intervals include dataset generation and are excluded even if nonzero.
    let mut measurements = Vec::new();
    for line in text
        .lines()
        .filter_map(|s| s.split_once("Average speed (2s): "))
        .skip((WARMUP / 2) as usize)
    {
        let value: f64 = line
            .1
            .trim()
            .strip_suffix(" Mh/s")
            .context("unexpected speed unit")?
            .parse()?;
        ensure!(
            value.is_finite() && value > 0.0 && value <= 1_000_000.0,
            "invalid speed"
        );
        measurements.push((value * 1e6).round() as u64);
    }
    ensure!(
        measurements.len() >= 3,
        "too few post-warmup speed readings"
    );
    Ok(measurements)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_and_capacity_are_checked_independently() -> Result<()> {
        let ticks = start_ticks(&fs::read_to_string("/proc/self/stat")?)?;
        assert!(ticks > 0);
        assert_eq!(
            start_ticks(&format!("10 (a ) b) {}42", "0 ".repeat(19)))?,
            42
        );
        assert!(start_ticks("missing").is_err());
        let mut base = idle();
        assert!(base.blockers("AUTOLYKOS2", false).is_empty());
        base.compute.insert(7);
        base.clients.insert(7, ticks);
        assert_eq!(base.blockers("ETCHASH", false), ["resident_clients"]);
        let mut now = base.clone();
        now.clients.insert(7, ticks + 1);
        assert!(base.matches(&now).is_err());
        now.free -= 1;
        now.busy = true;
        now.temp = 60;
        assert_eq!(
            now.blockers("AUTOLYKOS2", true),
            ["busy", "temperature", "memory"]
        );
        assert_eq!(now.blockers("ETCHASH", true), ["busy", "temperature"]);
        Ok(())
    }

    pub(super) fn idle() -> Sample {
        Sample {
            clients: BTreeMap::new(),
            started: Instant::now(),
            uuid: "GPU-test".into(),
            minor: 0,
            limit: 150000,
            free: 15000 * MIB,
            compute: BTreeSet::new(),
            graphics: BTreeSet::new(),
            power: 10000,
            temp: 59,
            busy: false,
        }
    }

    #[test]
    fn arrival_during_observation_stops_only_our_worker() -> Result<()> {
        let mut owner = Worker(Command::new("/usr/bin/sleep").arg("10").spawn()?);
        let child = Worker(Command::new("/usr/bin/sleep").arg("10").spawn()?);
        let pid = child.0.id();
        let base = idle();
        let result = supervise(child, Duration::from_secs(2), None, |worker, _| {
            let mut now = base.clone();
            now.compute.insert(worker);
            now.clients.insert(worker, 1);
            let seen = check_worker(&base, &now, worker, 59, None)?;
            ensure!(seen == Some((worker, 1)), "worker not observed");
            now.compute.insert(owner.0.id());
            now.clients.insert(owner.0.id(), 2);
            check_worker(&base, &now, worker, 59, seen)
        });
        assert_eq!(result.unwrap_err().to_string(), "unknown compute client");
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        assert!(owner.0.try_wait()?.is_none());
        Ok(())
    }

    #[test]
    fn slow_or_overheated_sample_interrupts_work() {
        let base = idle();
        let mut now = base.clone();
        now.started -= Duration::from_secs(2);
        assert!(check_worker(&base, &now, 1, 59, None).is_err());
        now.started = Instant::now();
        now.temp = 68;
        assert!(check_worker(&base, &now, 1, 64, None).is_err());
    }

    #[test]
    fn closed_control_pipe_stops_worker_before_observer_returns() -> Result<()> {
        let (reader, writer) = std::os::unix::net::UnixStream::pair()?;
        let child = Worker(Command::new("/usr/bin/sleep").arg("10").spawn()?);
        let pid = child.0.id();
        let path = format!("/proc/{pid}");
        let mut reaped = false;
        let result = supervise(
            child,
            Duration::from_secs(3),
            Some(Box::new(reader)),
            |_, stopped| {
                drop(writer);
                for _ in 0..100 {
                    if stopped.load(Ordering::Acquire) && !Path::new(&path).exists() {
                        reaped = true;
                        break;
                    }
                    sleep(Duration::from_millis(10));
                }
                Ok(())
            },
        );
        assert!(reaped);
        assert_eq!(result.unwrap_err().to_string(), "controller disconnected");
        Ok(())
    }

    #[test]
    fn observer_panic_does_not_wait_for_controller_eof() -> Result<()> {
        let (reader, _writer) = std::os::unix::net::UnixStream::pair()?;
        let child = Worker(Command::new("/usr/bin/sleep").arg("10").spawn()?);
        let path = format!("/proc/{}", child.0.id());
        let result = std::panic::catch_unwind(move || {
            supervise::<()>(
                child,
                Duration::from_secs(4),
                Some(Box::new(reader)),
                |_, _| panic!("observer failed"),
            )
        });
        assert!(result.is_err());
        for _ in 0..100 {
            if !Path::new(&path).exists() {
                return Ok(());
            }
            sleep(Duration::from_millis(10));
        }
        anyhow::bail!("worker survived observation failure")
    }

    #[test]
    fn operator_pause_reaps_worker_and_blocks_restart() -> Result<()> {
        use crate::trial_state::storage::Action;
        let dir = tempfile::tempdir()?;
        let state = State::isolated(&dir)?;
        let lock = state.acquire()?;
        let worker = Worker(Command::new("/usr/bin/sleep").arg("10").spawn()?);
        let pid = worker.0.id();
        let result = supervise(worker, Duration::from_secs(2), None, |_, _| {
            State::isolated(&dir)?.control(Action::Pause)?;
            state.check_enabled()
        });
        assert_eq!(result.unwrap_err().to_string(), "CUDA trial paused");
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        drop(lock);
        assert!(State::isolated(&dir)?.acquire().is_err());
        Ok(())
    }

    #[test]
    fn rapid_heating_stops_before_cutoff() {
        assert!(rapid_rise(64, 67));
        assert!(rapid_rise(67, 71));
        assert!(!rapid_rise(50, 66));
        assert!(!rapid_rise(67, 69));
        assert!(!rapid_rise(71, 68));
    }

    #[test]
    fn deadline_reaps_its_child_if_observation_stalls() -> Result<()> {
        let child = Command::new("/usr/bin/sleep").arg("5").spawn()?;
        let pid = child.id();
        let result = supervise(Worker(child), Duration::from_millis(10), None, |_, _| {
            sleep(Duration::from_millis(150));
            Ok(())
        });
        assert!(result.is_err());
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        Ok(())
    }

    #[test]
    fn excludes_startup_windows_and_refuses_unexpected_units() -> Result<()> {
        let mut log =
            String::from("Start Benchmark...\nNumber of Cuda supported GPUs: 1 \nETCHash: 220\n");
        log.push_str(&"Average speed (2s): 0.00 Mh/s\n".repeat(6));
        log.push_str(&"Average speed (2s): 10.01 Mh/s\n".repeat(3));
        assert_eq!(speeds(&log, Algorithm::Etchash)?, vec![10_010_000; 3]);
        assert!(speeds(&log, Algorithm::Autolykos).is_err());
        assert!(speeds(&log.replace("Mh/s", "Gh/s"), Algorithm::Etchash).is_err());
        assert!(speeds(&log.replace("10.01", "NaN"), Algorithm::Etchash).is_err());
        Ok(())
    }
}
