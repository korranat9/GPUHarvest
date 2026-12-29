//! One-shot Linux diagnostic. The planner never consumes these observations.
use anyhow::{Result, ensure};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Serialize)]
pub struct Reading {
    pub(crate) uuid: String,
    pub(crate) model: String,
    driver: String,
    pub(crate) memory_total_mib: Option<u32>,
    memory_used_mib: Option<u32>,
    pub(crate) power_limit_w: Option<f32>,
    temperature_c: Option<i32>,
    utilization_percent: Option<u8>,
}

fn parse(csv: &str) -> Result<Vec<Reading>> {
    let mut devices = vec![];
    let mut seen = BTreeSet::new();
    for row in csv.lines() {
        let fields: Vec<_> = row.split(',').map(str::trim).collect();
        let [uuid, model, driver, total, used, power, temp, util] = fields[..] else {
            anyhow::bail!("unexpected nvidia-smi row format");
        };
        ensure!(
            uuid.starts_with("GPU-") && uuid.len() > 4 && seen.insert(uuid),
            "invalid or duplicate GPU UUID"
        );
        devices.push(Reading {
            uuid: uuid.into(),
            model: model.into(),
            driver: driver.into(),
            memory_total_mib: total.parse().ok(),
            memory_used_mib: used.parse().ok(),
            power_limit_w: power.parse::<f32>().ok().filter(|w| w.is_finite()),
            temperature_c: temp.parse().ok(),
            utilization_percent: util.parse().ok().filter(|u| *u <= 100),
        });
    }
    ensure!(!devices.is_empty(), "no NVIDIA GPUs reported");
    Ok(devices)
}

#[cfg(target_os = "linux")]
pub fn read() -> Result<Vec<Reading>> {
    use anyhow::Context;
    let output = std::process::Command::new("/usr/bin/nvidia-smi")
        .args(["--query-gpu=uuid,name,driver_version,memory.total,memory.used,power.limit,temperature.gpu,utilization.gpu",
               "--format=csv,noheader,nounits"])
        .output().context("cannot execute /usr/bin/nvidia-smi")?;
    ensure!(output.status.success(), "nvidia-smi query failed");
    parse(std::str::from_utf8(&output.stdout)?)
}

#[test]
fn missing_metrics_are_unknown_and_duplicate_ids_fail() {
    let row = "GPU-example, Test Adapter, 1.0, 16311, 0, 150.00, [N/A], 0";
    let result = parse(row).unwrap();
    assert_eq!(result[0].temperature_c, None);
    assert_eq!(result[0].power_limit_w, Some(150.0));
    assert!(parse(&format!("{row}\n{row}")).is_err());
    assert!(parse("GPU-example, Test").is_err());
    assert!(parse("").is_err());
}
