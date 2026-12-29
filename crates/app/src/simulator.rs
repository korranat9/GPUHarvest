use gpuharvest_core::{Device, Event, HardwareProvider, Health, Lease, Snapshot, WorkloadObserver};
use std::collections::BTreeMap;

pub struct Simulator;

impl HardwareProvider for Simulator {
    fn devices(&self) -> BTreeMap<String, Device> {
        ["sim-0", "sim-1"]
            .map(|id| {
                (
                    id.into(),
                    Device {
                        model: "RTX 5060 Ti".into(),
                        memory_mib: 16384,
                        health: Health::Ready,
                    },
                )
            })
            .into()
    }
}

impl WorkloadObserver for Simulator {
    fn released(&self, _: &Lease) -> bool {
        // The explicit Verify event is the simulated completion signal.
        true
    }
}

pub const MINING: &str = include_str!("../../../examples/mining.json");
pub const DEMO: &str = include_str!("../../../examples/handoff.json");

pub fn replay(events: &[Event]) -> anyhow::Result<Vec<Snapshot>> {
    let mut state = Snapshot::new(&Simulator);
    let mut frames = vec![state.clone()];
    for event in events {
        state = state.plan(event, &Simulator)?;
        frames.push(state.clone());
    }
    Ok(frames)
}

#[test]
fn replay_is_deterministic_and_waits_for_both_drains() {
    use gpuharvest_core::Status;
    let events: Vec<Event> = serde_json::from_str(DEMO).unwrap();
    let frames = replay(&events).unwrap();
    assert_eq!(frames, replay(&events).unwrap());
    assert_eq!(frames[5].leases["inference"].status, Status::Pending);
    assert_eq!(frames[6].leases["inference"].status, Status::Granted);
    assert_eq!(frames[9].leases["inference"].status, Status::Released);
}

#[test]
fn mining_fixture_compares_each_card_independently() {
    let scenario: gpuharvest_core::economics::Scenario = serde_json::from_str(MINING).unwrap();
    let decisions = scenario.evaluate().unwrap();
    assert_eq!(decisions[0].selected.as_deref(), Some("Cobalt"));
    assert_eq!(decisions[0].estimates[0].net_milli_thb, 8138);
    assert_eq!(decisions[1].selected.as_deref(), Some("Amber"));
    assert_eq!(decisions[1].estimates[0].net_milli_thb, 8862);
}
