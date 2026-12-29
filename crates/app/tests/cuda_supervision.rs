#![cfg(all(target_os = "linux", feature = "cuda-trial"))]

//! Deliberately exercises an abrupt exit of a test-owned supervisor.
use anyhow::{Result, ensure};
use nvml_wrapper::Nvml;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

const CLI: &str = env!("CARGO_BIN_EXE_gpuharvest");

#[derive(PartialEq)]
struct Baseline {
    uuid: String,
    free: u64,
    compute: BTreeSet<u32>,
    graphics: BTreeSet<u32>,
    limit: u32,
}

fn inventory(nvml: &Nvml) -> Result<Vec<Baseline>> {
    (0..nvml.device_count()?)
        .map(|index| {
            let device = nvml.device_by_index(index)?;
            Ok(Baseline {
                uuid: device.uuid()?,
                free: device.memory_info()?.free,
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
                limit: device.power_management_limit()?,
            })
        })
        .collect()
}

fn control(mut command: Command, action: &str) -> Result<Value> {
    let output = command.args(["cuda-control", action]).output()?;
    ensure!(output.status.success(), "control command failed");
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[test]
#[ignore = "requires two idle NVIDIA GPUs and explicit approval for real CUDA workers"]
fn pause_and_parent_exit_release_both_contexts() -> Result<()> {
    let sharing = match std::env::var("GPUHARVEST_TEST_CUDA").as_deref() {
        Ok("dedicated") => false,
        Ok("allow-resident") => true,
        _ => anyhow::bail!("set GPUHARVEST_TEST_CUDA only on an authorized host"),
    };
    ensure!(
        control(Command::new(CLI), "status")?["paused"] == false,
        "CUDA trials are paused"
    );
    let nvml = Nvml::init()?;
    let baseline = inventory(&nvml)?;
    ensure!(baseline.len() == 2, "requires two GPUs");
    let sandbox = tempfile::tempdir()?;
    let command = || {
        let mut cmd = Command::new(CLI);
        cmd.env("XDG_STATE_HOME", sandbox.path())
            .env("TMPDIR", sandbox.path());
        cmd
    };
    let trial = || {
        let mut cmd = command();
        cmd.args(["cuda-trial", "--execute"]).stdout(Stdio::null());
        if sharing {
            cmd.arg("--allow-resident");
        }
        cmd
    };

    for crash in [false, true] {
        let mut parent = trial().spawn()?;
        let deadline = Instant::now() + Duration::from_secs(8);
        while control(command(), "status")?["last"]["phase"] != "running" {
            ensure!(parent.try_wait()?.is_none(), "trial ended before placement");
            ensure!(Instant::now() < deadline, "timed out waiting for workers");
            sleep(Duration::from_millis(100));
        }
        if crash {
            parent.kill()?;
        } else {
            ensure!(control(command(), "pause")?["paused"] == true);
        }
        ensure!(!parent.wait()?.success());
        let deadline = Instant::now() + Duration::from_secs(5);
        while inventory(&nvml)? != baseline {
            ensure!(
                Instant::now() < deadline,
                "original GPU clients or memory did not return"
            );
            sleep(Duration::from_millis(100));
        }
        if crash {
            sleep(Duration::from_secs(5));
            ensure!(control(command(), "status")?["last"]["phase"] == "interrupted");
        } else {
            ensure!(control(command(), "status")?["last"]["phase"] == "stopped");
            ensure!(!trial().status()?.success());
            ensure!(control(command(), "resume")?["paused"] == false);
            ensure!(inventory(&nvml)? == baseline);
        }
    }
    Ok(())
}
