//! Pure transitions for exclusive, whole-device leases. Time advances only by event.
pub mod economics;
mod planner;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Ready,
    External,
    Stale,
    Hot,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    pub model: String,
    pub memory_mib: u32,
    pub health: Health,
}

pub trait HardwareProvider {
    fn devices(&self) -> BTreeMap<String, Device>;
}

pub trait WorkloadObserver {
    /// Return true only for a confirmed drain of this specific lease generation.
    fn released(&self, lease: &Lease) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    Game,
    Media,
    Inference,
    Background,
}

impl Profile {
    pub fn priority(self) -> u8 {
        match self {
            Self::Game => 100,
            Self::Media => 95,
            Self::Inference => 90,
            Self::Background => 10,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: String,
    pub profile: Profile,
    pub gpus: Vec<String>,
    pub memory_mib: u32,
    pub ttl_s: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Granted,
    Draining,
    Verifying,
    Released,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Available,
    Protected,
    UnsafeDevice,
    Reclaim,
    Queue,
    Paused,
    Cancelled,
    ReleaseRequested,
    Expired,
    Restart,
    Verified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Lease {
    pub request: Request,
    pub generation: u64,
    pub requested_s: u64,
    pub expires_s: u64,
    pub granted_s: Option<u64>,
    pub status: Status,
    pub reason: Reason,
}

impl Lease {
    pub fn holds_devices(&self) -> bool {
        matches!(
            self.status,
            Status::Granted | Status::Draining | Status::Verifying
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub reserve_mib: u32,
    pub max_ttl_s: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            reserve_mib: 512,
            max_ttl_s: 86400,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Request {
        request: Request,
    },
    Renew {
        id: String,
        generation: u64,
        ttl_s: u32,
    },
    Release {
        id: String,
        generation: u64,
    },
    Verify {
        id: String,
        generation: u64,
    },
    Observe {
        gpu: String,
        health: Health,
    },
    Advance {
        seconds: u32,
    },
    Pause {
        paused: bool,
    },
    Configure {
        policy: Policy,
    },
    Restart,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub revision: u64,
    pub now_s: u64,
    pub paused: bool,
    pub policy: Policy,
    pub devices: BTreeMap<String, Device>,
    pub leases: BTreeMap<String, Lease>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("invalid or duplicate GPU, or insufficient per-device memory")]
    Capacity,
    #[error("use a unique ID of 1-48 ASCII letters, digits, dashes or underscores")]
    InvalidId,
    #[error("request ID already belongs to a different request")]
    Conflict,
    #[error("unknown lease or GPU")]
    Missing,
    #[error("invalid duration or policy, or leases still outstanding")]
    InvalidPolicy,
    #[error("stale generation or invalid lease transition")]
    Stale,
    #[error("release has not been confirmed for the whole group")]
    Unverified,
    #[error("simulation counter overflow")]
    Overflow,
}
