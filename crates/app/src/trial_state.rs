//! The monitor reads a typed snapshot. It never reads worker output or issues commands.
use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
pub mod storage;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kernel {
    Affine,
    Transpose,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Job {
    First,
    Second,
    Paired,
    ResumeFirst,
    ResumeSecond,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub gpu: u32,
    pub kernel: Kernel,
    pub lease: Job,
    pub generation: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub assignments: [Assignment; 2],
    pub verified_batches: [u32; 2],
    pub mean_kernel_us: [f64; 2],
    pub board_energy_mj: [u64; 2],
    pub window_ms: u64,
    pub drain_ms: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Preflight,
    Running,
    Draining,
    Complete,
    Stopped,
    Aborted,
    Interrupted,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub started_ms: u64,
    pub updated_ms: u64,
    pub phase: Phase,
    pub current: Option<[Assignment; 2]>,
    pub stages: Vec<Stage>,
}

impl Run {
    #[cfg(any(test, all(target_os = "linux", feature = "cuda-trial")))]
    pub fn start(now: u64) -> Self {
        Self {
            started_ms: now,
            updated_ms: now,
            phase: Phase::Preflight,
            current: None,
            stages: Vec::new(),
        }
    }

    #[cfg(any(test, target_os = "linux"))]
    pub fn observed(mut self, now: u64) -> Self {
        if matches!(
            self.phase,
            Phase::Preflight | Phase::Running | Phase::Draining
        ) && now
            .checked_sub(self.updated_ms)
            .is_none_or(|age| age >= 5000)
        {
            self.phase = Phase::Interrupted;
            self.current = None;
        }
        self
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct View {
    pub paused: bool,
    pub last: Option<Run>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_trials_never_masquerade_as_verified_releases() {
        let mut run = Run::start(10);
        for phase in [Phase::Running, Phase::Preflight, Phase::Draining] {
            run.phase = phase;
            assert_eq!(run.clone().observed(5009).phase, phase);
            assert_eq!(run.clone().observed(5010).phase, Phase::Interrupted);
            assert_eq!(run.clone().observed(1).phase, Phase::Interrupted);
        }
        run.phase = Phase::Complete;
        assert_eq!(run.observed(9000).phase, Phase::Complete);
    }

    #[test]
    fn reject_unexpected_text_fields() {
        let mut json = serde_json::to_value(Run::start(1)).unwrap();
        json["command"] = "private".into();
        assert!(serde_json::from_value::<Run>(json).is_err());
        let json = r#"{"gpu":1,"kernel":"affine","lease":"secret","generation":1}"#;
        assert!(serde_json::from_str::<Assignment>(json).is_err());
    }
}
