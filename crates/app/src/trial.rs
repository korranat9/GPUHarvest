//! A private, single-use scheduler for two bounded diagnostic slots.
mod guard;
#[cfg(all(target_os = "linux", feature = "cuda-trial"))]
pub mod linux;

use anyhow::{Result, ensure};
use gpuharvest_core::{
    Device, Event, HardwareProvider, Health, Lease, Profile, Request, Snapshot, Status,
    WorkloadObserver,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kernel {
    Affine,
    Transpose,
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Assignment {
    gpu: u32,
    kernel: Kernel,
    lease: &'static str,
    generation: u64,
}

#[derive(Serialize)]
struct Stage {
    assignments: [Assignment; 2],
    verified_batches: [u32; 2],
    drain_ms: u128,
}

trait Workers {
    /// Return after both placements have been checked and exercised.
    fn exercise(&mut self, assignments: &[Assignment; 2]) -> Result<()>;
    /// Require successful exits, checked results and restored device baselines.
    fn drain(&mut self) -> Result<[u32; 2]>;
}

struct Slots([(u32, u32); 2]);

impl HardwareProvider for Slots {
    fn devices(&self) -> BTreeMap<String, Device> {
        self.0
            .iter()
            .map(|&(index, free)| {
                (
                    slot(index),
                    Device {
                        model: "CUDA trial slot".into(),
                        memory_mib: free,
                        health: Health::Ready,
                    },
                )
            })
            .collect()
    }
}

fn slot(index: u32) -> String {
    format!("trial-{index}")
}

struct Receipt<'a>(Option<&'a Lease>);

impl WorkloadObserver for Receipt<'_> {
    fn released(&self, lease: &Lease) -> bool {
        self.0 == Some(lease)
    }
}

fn request(id: &str, profile: Profile, indices: &[u32]) -> Event {
    Event::Request {
        request: Request {
            id: id.into(),
            profile,
            gpus: indices.iter().copied().map(slot).collect(),
            memory_mib: guard::BUDGET_MIB,
            ttl_s: 60,
        },
    }
}

fn handoff(mut slots: Slots, workers: &mut impl Workers) -> Result<Vec<Stage>> {
    // Give the first job the most free memory. Keep that order across the swap.
    slots
        .0
        .sort_by_key(|&(gpu, free)| (std::cmp::Reverse(free), gpu));
    let indices = slots.0.map(|(gpu, _)| gpu);
    ensure!(indices[0] != indices[1], "duplicate GPU");
    let mut state = Snapshot::new(&slots);
    let background = &["first", "second"][..];
    let owner = "paired";
    let resumed = &["resume-first", "resume-second"][..];
    let mut stages = Vec::new();
    let mut kernels = [Kernel::Affine, Kernel::Transpose];

    for ids in [background, &[owner], resumed] {
        if ids.len() == 2 {
            for (&id, gpu) in ids.iter().zip(indices) {
                state = state.plan(&request(id, Profile::Background, &[gpu]), &Receipt(None))?;
            }
        }
        let placements = [ids[0], *ids.last().unwrap()];
        let assignments = [0, 1].map(|i| Assignment {
            gpu: indices[i],
            kernel: kernels[i],
            lease: placements[i],
            generation: state.leases[placements[i]].generation,
        });
        for job in assignments {
            let lease = &state.leases[job.lease];
            ensure!(
                lease.status == Status::Granted && lease.request.gpus.contains(&slot(job.gpu)),
                "missing placement grant"
            );
        }
        workers.exercise(&assignments)?;
        let start = Instant::now();
        if ids == background {
            state = state.plan(
                &request(owner, Profile::Inference, &indices),
                &Receipt(None),
            )?;
            ensure!(
                state.leases[owner].status == Status::Pending,
                "premature grant"
            );
        } else {
            for &id in ids {
                state = state.plan(
                    &Event::Release {
                        id: id.into(),
                        generation: state.leases[id].generation,
                    },
                    &Receipt(None),
                )?;
            }
        }

        let draining: Vec<_> = ids.iter().map(|&id| state.leases[id].clone()).collect();
        ensure!(
            draining.iter().all(|l| l.status == Status::Draining),
            "missing drain"
        );
        let verified_batches = workers.drain()?;
        ensure!(!verified_batches.contains(&0), "no verified results");
        for lease in &draining {
            state = state.plan(
                &Event::Verify {
                    id: lease.request.id.clone(),
                    generation: lease.generation,
                },
                &Receipt(Some(lease)),
            )?;
        }
        stages.push(Stage {
            assignments,
            verified_batches,
            drain_ms: start.elapsed().as_millis(),
        });
        kernels.swap(0, 1);
    }
    ensure!(
        state.leases.values().all(|l| l.status == Status::Released),
        "incomplete drain"
    );
    Ok(stages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        running: bool,
        starts: usize,
        fail_drain: bool,
    }

    impl Workers for Fake {
        fn exercise(&mut self, _: &[Assignment; 2]) -> Result<()> {
            assert!(!self.running);
            self.running = true;
            self.starts += 1;
            Ok(())
        }
        fn drain(&mut self) -> Result<[u32; 2]> {
            assert!(self.running);
            ensure!(!self.fail_drain, "still running");
            self.running = false;
            Ok([1, 1])
        }
    }

    #[test]
    fn assigns_by_headroom_swaps_as_a_group_and_restores() -> Result<()> {
        let mut workers = Fake::default();
        let stages = handoff(Slots([(0, 4096), (1, 8192)]), &mut workers)?;
        assert_eq!(stages.len(), 3);
        assert!(!workers.running);
        for stage in &stages {
            assert_eq!(stage.assignments.map(|a| a.gpu), [1, 0]);
        }
        let [first, second] = stages[1].assignments;
        assert_eq!(first.lease, second.lease);
        assert_eq!(first.generation, second.generation);
        assert_eq!(first.kernel, Kernel::Transpose);
        assert_eq!(second.kernel, Kernel::Affine);
        for i in 0..2 {
            assert_ne!(
                stages[0].assignments[i].kernel,
                stages[1].assignments[i].kernel
            );
            assert_eq!(
                stages[0].assignments[i].kernel,
                stages[2].assignments[i].kernel
            );
        }
        Ok(())
    }

    #[test]
    fn never_reassigns_after_an_unconfirmed_drain() {
        let mut workers = Fake {
            fail_drain: true,
            ..Fake::default()
        };
        assert!(handoff(Slots([(0, 4096), (1, 8192)]), &mut workers).is_err());
        assert_eq!(workers.starts, 1);
    }
}
