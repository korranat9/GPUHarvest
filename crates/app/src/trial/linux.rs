use super::guard::{MIB, Reading};
use super::*;
use crate::trial_state::{
    Phase, Run,
    storage::{State, now_ms},
};
use anyhow::Context;
use nvml_wrapper::{
    Nvml,
    enum_wrappers::device::{ComputeMode, TemperatureSensor},
};
use serde::Serialize;
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command, Stdio},
    thread::sleep,
    time::Duration,
};

const WORKER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cuda-worker"));
const POLL: Duration = Duration::from_millis(100);
const TIMEOUT: Duration = Duration::from_secs(3);
fn read(nvml: &Nvml, index: u32) -> Result<(Reading, u32)> {
    let device = nvml.device_by_index(index)?;
    let utilization = device.utilization_rates()?;
    let free = device.memory_info()?.free;
    ensure!(
        device.compute_mode()? == ComputeMode::Default,
        "unsupported compute mode"
    );
    ensure!(free >= 2048 * MIB, "insufficient free memory");
    ensure!(
        device.temperature(TemperatureSensor::Gpu)? < 65,
        "temperature guard"
    );
    ensure!(
        utilization.gpu <= 5
            && utilization.memory <= 5
            && device.encoder_utilization()?.utilization == 0
            && device.decoder_utilization()?.utilization == 0,
        "GPU activity guard"
    );
    let limit = device.power_management_limit()?;
    let power = device.power_usage()?;
    ensure!(limit > 0 && power <= limit, "invalid power sample");
    Ok((
        Reading {
            uuid: device.uuid()?,
            compute: device
                .running_compute_processes()?
                .into_iter()
                .map(|p| p.pid)
                .collect(),
            graphics: device
                .running_graphics_processes()?
                .into_iter()
                .map(|p| p.pid)
                .collect(),
            free,
            limit,
        },
        power,
    ))
}

#[derive(Clone, Serialize)]
struct Card {
    gpu: u32,
    resident_clients: usize,
    free_mib: u64,
    peak_delta_mib: u64,
    final_delta_bytes: i128,
}

struct Trial<'a> {
    state: &'a State,
    run: &'a mut Run,
    power_mw: [u32; 2],
    window: measure::Window,
    nvml: Nvml,
    baseline: [Reading; 2],
    cards: [Card; 2],
    binary: &'a Path,
    children: Vec<(u32, Child)>,
}

impl Drop for Trial<'_> {
    fn drop(&mut self) {
        // Never signal a PID obtained from telemetry. Retain only direct child handles.
        for (_, child) in &mut self.children {
            drop(child.stdin.take());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Trial<'_> {
    /// While starting, wait for both compute contexts. Otherwise require
    /// the original process sets and wait for all borrowed memory to return.
    fn sample(&mut self) -> Result<bool> {
        let started = Instant::now();
        ensure!(self.nvml.device_count()? == 2, "device inventory changed");
        let mut ready = true;
        for (i, base) in self.baseline.iter().enumerate() {
            let gpu = i as u32;
            let (now, power) = read(&self.nvml, gpu).with_context(|| format!("GPU {gpu}"))?;
            self.power_mw[i] = power;
            let card = &mut self.cards[i];
            let delta = base.free.saturating_sub(now.free);
            card.peak_delta_mib = card.peak_delta_mib.max(delta.div_ceil(MIB));
            card.final_delta_bytes = i128::from(base.free) - i128::from(now.free);

            let child =
                if let Some((_, child)) = self.children.iter_mut().find(|(id, _)| *id == gpu) {
                    ensure!(child.try_wait()?.is_none(), "worker exited early");
                    Some(child.id())
                } else {
                    None
                };
            ready &= base
                .ready(now, child)
                .with_context(|| format!("GPU {gpu}"))?;
        }
        ensure!(
            started.elapsed() < Duration::from_secs(1),
            "stale NVML sample"
        );
        Ok(ready)
    }

    /// On a failed run, close only our pipes and confirm the original host
    /// baselines independently of the pause marker. Never issue another grant.
    fn stop_and_confirm(&mut self) -> Result<()> {
        for (_, child) in &mut self.children {
            drop(child.stdin.take());
        }
        let deadline = Instant::now() + TIMEOUT;
        for (_, child) in &mut self.children {
            while child.try_wait()?.is_none() {
                ensure!(Instant::now() < deadline, "worker stop timed out");
                sleep(Duration::from_millis(10));
            }
        }
        self.children.clear();
        while !self.sample()? {
            ensure!(Instant::now() < deadline, "release not confirmed");
            sleep(POLL);
        }
        Ok(())
    }

    fn wait_ready(&mut self) -> Result<()> {
        let deadline = Instant::now() + TIMEOUT;
        while !self.sample()? {
            self.state.check_enabled()?;
            ensure!(
                Instant::now() < deadline,
                "GPU placement or memory check timed out"
            );
            sleep(POLL);
        }
        Ok(())
    }
}

impl Workers for Trial<'_> {
    fn exercise(&mut self, assignments: &[Assignment; 2]) -> Result<()> {
        ensure!(self.children.is_empty(), "previous workers still present");
        self.wait_ready()?;
        for job in assignments {
            self.state.check_enabled()?;
            let child = Command::new(self.binary)
                .env_clear()
                .env(
                    "CUDA_VISIBLE_DEVICES",
                    &self.baseline[job.gpu as usize].uuid,
                )
                .env("CUDA_CACHE_DISABLE", "1")
                .arg(match job.kernel {
                    Kernel::Affine => "affine",
                    Kernel::Transpose => "transpose",
                })
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            self.children.push((job.gpu, child));
        }
        self.wait_ready()?;
        self.state.check_enabled()?;
        self.run.phase = Phase::Running;
        self.run.current = Some(*assignments);
        self.state.publish(self.run)?;
        self.state.check_enabled()?;
        self.window = measure::Window::default();
        let mut last = Instant::now();
        for (_, child) in &mut self.children {
            child
                .stdin
                .as_mut()
                .context("missing control pipe")?
                .write_all(b"G")?;
        }
        for _ in 0..20 {
            sleep(POLL);
            self.state.check_enabled()?;
            let before = self.power_mw;
            ensure!(self.sample()?, "lost compute context");
            let now = Instant::now();
            self.window.add(now - last, before, self.power_mw)?;
            last = now;
        }
        Ok(())
    }

    fn drain(&mut self) -> Result<Measurements> {
        for (_, child) in &mut self.children {
            drop(child.stdin.take());
        }
        let deadline = Instant::now() + TIMEOUT;
        self.run.phase = Phase::Draining;
        self.state.publish(self.run)?;
        let mut data = Measurements {
            verified_batches: [0; 2],
            mean_kernel_us: [0.0; 2],
            board_energy_mj: [0; 2],
            window_ms: self.window.duration.as_millis() as u64,
        };
        for (i, (gpu, child)) in self.children.iter_mut().enumerate() {
            let exit = loop {
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                ensure!(Instant::now() < deadline, "worker drain timed out");
                sleep(Duration::from_millis(10));
            };
            ensure!(exit.success(), "GPU {gpu} verification failed: {exit}");
            let mut output = String::new();
            child
                .stdout
                .take()
                .context("missing results")?
                .read_to_string(&mut output)?;
            (data.verified_batches[i], data.mean_kernel_us[i]) = measure::parse(&output)?;
            data.board_energy_mj[i] = self.window.energy(*gpu);
        }
        self.children.clear();
        self.wait_ready()?;
        Ok(data)
    }

    fn verified(&mut self, stage: &Stage) -> Result<()> {
        self.run.stages.push(stage.clone());
        self.run.current = None;
        self.state.publish(self.run)
    }
}

#[derive(Serialize)]
pub struct Report {
    executed: bool,
    cards: [Card; 2],
    stages: Vec<Stage>,
}

pub fn run(execute: bool, allow_resident: bool) -> Result<Report> {
    let state = State::local()?;
    let _session = state.acquire()?;
    let mut run = Run::start(now_ms());
    if execute {
        state.publish(&mut run)?;
    }
    let result = supervise(execute, allow_resident, &state, &mut run);
    if execute {
        run.phase = if result.is_ok() {
            Phase::Complete
        } else if run.phase == Phase::Stopped {
            Phase::Stopped
        } else {
            Phase::Aborted
        };
        run.current = None;
        state.publish(&mut run)?;
    }
    result
}

fn supervise(execute: bool, allow_resident: bool, state: &State, run: &mut Run) -> Result<Report> {
    let lock = fs::File::open("/proc/self/exe")?;
    lock.try_lock()
        .context("another trial may be running from this executable")?;
    let nvml = Nvml::init()?;
    ensure!(
        nvml.device_count()? == 2,
        "requires exactly two NVIDIA GPUs"
    );
    let baseline = [read(&nvml, 0)?.0, read(&nvml, 1)?.0];
    ensure!(baseline[0].uuid != baseline[1].uuid, "duplicate UUID");
    let cards = [0, 1].map(|i| Card {
        gpu: i as u32,
        resident_clients: baseline[i].compute.union(&baseline[i].graphics).count(),
        free_mib: baseline[i].free / MIB,
        peak_delta_mib: 0,
        final_delta_bytes: 0,
    });
    ensure!(
        allow_resident || cards.iter().all(|card| card.resident_clients == 0),
        "resident GPU clients detected. Sharing requires --allow-resident"
    );
    let slots = Slots(
        cards
            .each_ref()
            .map(|card| (card.gpu, card.free_mib as u32)),
    );
    let dir = tempfile::Builder::new()
        .prefix("gpuharvest-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let binary = dir.path().join("cuda-worker");
    let mut trial = Trial {
        state,
        run,
        window: measure::Window::default(),
        power_mw: [0; 2],
        nvml,
        baseline,
        cards,
        binary: &binary,
        children: Vec::new(),
    };
    for _ in 0..10 {
        sleep(POLL);
        state.check_enabled()?;
        ensure!(trial.sample()?, "unstable memory baseline");
    }
    let mut stages = Vec::new();
    if execute {
        fs::write(&binary, WORKER)?;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
        stages = match handoff(slots, &mut trial) {
            Ok(stages) => stages,
            Err(error) => {
                if trial.stop_and_confirm().is_ok() {
                    trial.run.phase = Phase::Stopped;
                }
                return Err(error);
            }
        };
    }
    Ok(Report {
        executed: execute,
        cards: trial.cards.clone(),
        stages,
    })
}
