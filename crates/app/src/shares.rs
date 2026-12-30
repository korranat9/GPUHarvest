//! Summarize observed lolMiner messages. Never echo raw log lines.
use anyhow::{Result, ensure};
use serde::Serialize;
use std::{collections::BTreeMap, io::Read};

const LIMIT: u64 = 16 << 20;

#[derive(Debug, Default, Serialize)]
pub struct Counts {
    accepted: u64,
    rejected: u64,
    max_accepted_latency_ms: Option<u32>,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    miner_devices: BTreeMap<u32, Counts>,
    unrecognized_share_lines: u64,
}

fn plain(line: &str) -> String {
    let mut chars = line.chars().peekable();
    let mut output = String::new();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.next_if_eq(&'[').is_some() {
            for code in chars.by_ref() {
                if ('@'..='~').contains(&code) {
                    break;
                }
            }
        } else {
            output.push(c);
        }
    }
    output
}

fn event(line: &str) -> Option<(u32, bool, Option<u32>)> {
    let (device, message) = line.trim().strip_prefix("GPU ")?.split_once(": Share ")?;
    let index = device.parse().ok()?;
    let (status, details) = message.split_once(' ').unwrap_or((message, ""));
    match status {
        "accepted" => {
            let latency = details
                .strip_prefix('(')?
                .strip_suffix(" ms)")?
                .parse()
                .ok()?;
            Some((index, true, Some(latency)))
        }
        "rejected" => Some((index, false, None)),
        _ => None,
    }
}

pub fn summarize(input: impl Read) -> Result<Report> {
    let mut buf = Vec::new();
    input.take(LIMIT + 1).read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 <= LIMIT, "log exceeds 16 MiB");
    let mut report = Report::default();
    for raw in String::from_utf8_lossy(&buf).split(['\r', '\n']) {
        let line = plain(raw);
        if let Some((device, accepted, latency)) = event(&line) {
            let counts = report.miner_devices.entry(device).or_default();
            if accepted {
                counts.accepted += 1;
                counts.max_accepted_latency_ms = counts.max_accepted_latency_ms.max(latency);
            } else {
                counts.rejected += 1;
            }
        } else if line.contains("Share ") {
            report.unrecognized_share_lines += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separates_devices_and_discards_sensitive_details() -> Result<()> {
        let log=b"Wallet: secret\n\x1b[38;2;180;242;130mGPU 0: Share accepted (94 ms)\x1b[0m\rGPU 1: Share rejected (secret)\nGPU 0: Share accepted (12 ms)\nGPU 0: Share accepted (bad)\n";
        let report = summarize(&log[..])?;
        assert_eq!(report.miner_devices[&0].accepted, 2);
        assert_eq!(report.miner_devices[&0].max_accepted_latency_ms, Some(94));
        assert_eq!(report.miner_devices[&1].rejected, 1);
        assert_eq!(report.unrecognized_share_lines, 1);
        assert!(!serde_json::to_string(&report)?.contains("secret"));
        Ok(())
    }
    #[test]
    fn ignores_connection_and_bounds_input() -> Result<()> {
        assert!(
            summarize(&b"Connected to: example"[..])?
                .miner_devices
                .is_empty()
        );
        assert!(summarize(std::io::repeat(0)).is_err());
        Ok(())
    }
}
