//! Read-only first-run guidance. This command never records consent.
use super::*;
use crate::trial_state::View;
use serde_json::{Value, json};

#[cfg(target_os = "linux")]
pub fn check() -> Value {
    let state = crate::trial_state::storage::State::local()
        .and_then(|s| s.read())
        .ok();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(super::nvidia::inventory());
    });
    let inventory = rx.recv_timeout(STALE).ok().and_then(Result::ok);
    guidance(inventory, state, cfg!(feature = "cuda-trial"))
}

fn guidance(inventory: Option<(Vec<Reading>, String)>, state: Option<View>, built: bool) -> Value {
    let sample = inventory.and_then(|(rows, driver)| Fleet::default().update(rows, driver, 0).ok());
    let mut devices = Vec::new();
    let mut steps = Vec::new();
    if let Some(snapshot) = &sample {
        for card in &snapshot.devices {
            devices.push(json!({
                "index": card.index, "model": card.model,
                "memory_mib": card.metrics.memory_total_mib,
                "health": card.health, "clients": card.metrics.processes,
            }));
        }
        steps.push("Run gpuharvest monitor and open http://127.0.0.1:8787/ locally.");
        if snapshot.devices.iter().any(|c| c.health != Health::Ready) {
            steps.push("A device is busy, hot or has incomplete readings. Keep existing clients protected.");
        }
    } else {
        steps.push(
            "Check the NVIDIA driver, NVML and device permissions. The simulator works offline.",
        );
    }
    steps.push("Run gpuharvest simulate to preview a handoff without starting jobs.");
    let paused = state.map(|s| s.paused);
    if paused.is_none() {
        steps.push("Check the unprivileged account and private CUDA state directory.");
    } else if paused == Some(true) {
        steps.push("CUDA trials are paused. Review gpuharvest cuda-control status.");
    } else if built && devices.len() == 2 {
        steps.push("Optional CUDA preflight only: gpuharvest cuda-trial");
    }
    json!({
        "mode": "read_only",
        "monitor_available": sample.is_some(),
        "driver": sample.map(|s| s.driver),
        "devices": devices,
        "cuda_trial_built": built,
        "cuda_paused": paused,
        "next_steps": steps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_driver_and_state_preserve_offline_guidance() {
        let report = guidance(None, None, false);
        assert_eq!(report["monitor_available"], false);
        assert!(report["cuda_paused"].is_null());
        assert!(report.to_string().contains("gpuharvest simulate"));
        assert!(!report.to_string().contains("--execute"));
    }

    #[test]
    fn protected_clients_and_pause_survive_setup_without_identifiers() {
        let rows = (0..2)
            .map(|index| Reading {
                uuid: format!("private-{index}"),
                index,
                model: "Test GPU".into(),
                metrics: Metrics {
                    processes: Some(1),
                    ..Metrics::default()
                },
            })
            .collect();
        let report = guidance(
            Some((rows, "driver".into())),
            Some(View {
                paused: true,
                last: None,
            }),
            true,
        );
        assert_eq!(report["devices"][1]["health"], "external");
        assert_eq!(report["cuda_paused"], true);
        let text = report.to_string();
        assert!(!text.contains("private-") && !text.contains("--execute"));
        assert!(text.contains("cuda-control status"));
    }
}
