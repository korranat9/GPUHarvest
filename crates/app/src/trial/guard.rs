use anyhow::{Result, ensure};
use std::collections::BTreeSet;

pub(super) const MIB: u64 = 1 << 20;
pub(super) const BUDGET_MIB: u32 = 512;

#[derive(Clone)]
pub(super) struct Reading {
    pub uuid: String,
    pub compute: BTreeSet<u32>,
    pub graphics: BTreeSet<u32>,
    pub free: u64,
    pub limit: u32,
}

impl Reading {
    /// Only subtract the live child assigned to this device. A missing
    /// context may still be starting. Any unrelated change aborts the trial.
    pub fn ready(&self, mut now: Self, child: Option<u32>) -> Result<bool> {
        ensure!(
            self.uuid == now.uuid && self.limit == now.limit,
            "device or limit changed"
        );
        ensure!(
            self.free.saturating_sub(now.free) <= u64::from(BUDGET_MIB) * MIB,
            "memory budget exceeded"
        );
        let ready = match child {
            Some(pid) => now.compute.remove(&pid),
            None => now.free >= self.free,
        };
        ensure!(
            now.compute == self.compute && now.graphics == self.graphics,
            "resident clients changed or worker misplaced"
        );
        Ok(ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn baseline() -> Reading {
        Reading {
            uuid: "example".into(),
            compute: BTreeSet::from([1]),
            graphics: BTreeSet::from([1, 2]),
            free: 4096 * MIB,
            limit: 150000,
        }
    }

    #[test]
    fn only_the_assigned_compute_context_can_be_added() -> Result<()> {
        let base = baseline();
        assert!(!base.ready(base.clone(), Some(3))?);
        let mut now = base.clone();
        now.compute.insert(3);
        assert!(base.ready(now.clone(), Some(3))?);
        assert!(base.ready(now.clone(), Some(4)).is_err());
        assert!(base.ready(now.clone(), None).is_err());
        now.graphics.remove(&2);
        assert!(base.ready(now, Some(3)).is_err());
        Ok(())
    }

    #[test]
    fn checks_memory_before_reuse_and_rejects_device_drift() -> Result<()> {
        let base = baseline();
        let mut now = base.clone();
        now.free -= 1;
        assert!(!base.ready(now.clone(), None)?);
        now.free -= u64::from(BUDGET_MIB) * MIB;
        assert!(base.ready(now, None).is_err());
        let mut now = base.clone();
        now.limit += 1;
        assert!(base.ready(now, None).is_err());
        let mut now = base.clone();
        now.uuid.push('2');
        assert!(base.ready(now, None).is_err());
        assert!(base.ready(base.clone(), None)?);
        Ok(())
    }
}
