use gpuharvest_core::*;
use proptest::prelude::*;
use std::collections::BTreeMap;

struct Rig(bool);
impl HardwareProvider for Rig {
    fn devices(&self) -> BTreeMap<String, Device> {
        [("a", 8192), ("b", 4096)]
            .map(|(id, memory_mib)| {
                (
                    id.into(),
                    Device {
                        model: "fixture".into(),
                        memory_mib,
                        health: Health::Ready,
                    },
                )
            })
            .into()
    }
}
impl WorkloadObserver for Rig {
    fn released(&self, _: &Lease) -> bool {
        self.0
    }
}

fn request(id: &str, profile: Profile, gpus: &str) -> Event {
    Event::Request {
        request: Request {
            id: id.into(),
            profile,
            gpus: gpus.chars().map(|c| c.to_string()).collect(),
            memory_mib: 2048,
            ttl_s: 10,
        },
    }
}

fn play(events: &[Event]) -> Snapshot {
    events
        .iter()
        .fold(Snapshot::new(&Rig(false)), |state, event| {
            state.plan(event, &Rig(true)).unwrap()
        })
}

#[test]
fn group_never_drains_background_if_another_member_is_protected() {
    let state = play(&[
        request("batch", Profile::Background, "a"),
        request("video", Profile::Media, "b"),
        request("game", Profile::Game, "ab"),
    ]);
    assert_eq!(state.leases["game"].reason, Reason::Protected);
    assert_eq!(state.leases["batch"].status, Status::Granted);
    assert_eq!(state.leases["video"].status, Status::Granted);
}

#[test]
fn no_pooling_duplicates_or_oversubscription() {
    for gpus in ["", "aa", "c"] {
        assert_eq!(
            play(&[]).plan(&request("x", Profile::Game, gpus), &Rig(true)),
            Err(Error::Capacity)
        );
    }
    let Event::Request { mut request } = request("x", Profile::Game, "ab") else {
        unreachable!()
    };
    request.memory_mib = 3585;
    assert_eq!(
        play(&[]).plan(&Event::Request { request }, &Rig(true)),
        Err(Error::Capacity)
    );
}

#[test]
fn pending_group_blocks_new_background_until_cancellation() {
    let state = play(&[
        request("a", Profile::Game, "a"),
        request("b", Profile::Inference, "ab"),
        request("c", Profile::Background, "b"),
    ]);
    assert_eq!(state.leases["c"].reason, Reason::Queue);
    let next = state
        .plan(
            &Event::Release {
                id: "b".into(),
                generation: 2,
            },
            &Rig(false),
        )
        .unwrap();
    assert_eq!(next.leases["b"].reason, Reason::Cancelled);
    assert_eq!(next.leases["c"].status, Status::Granted);
}

#[test]
fn expiry_is_not_a_release_and_stale_events_do_not_reopen_leases() {
    let state = play(&[
        request("x", Profile::Game, "a"),
        Event::Advance { seconds: 10 },
        request("y", Profile::Game, "a"),
    ]);
    assert_eq!(state.leases["x"].status, Status::Verifying);
    assert_eq!(state.leases["y"].status, Status::Pending);
    let event = Event::Verify {
        id: "x".into(),
        generation: 2,
    };
    assert_eq!(state.plan(&event, &Rig(false)), Err(Error::Unverified));
    let next = state.plan(&event, &Rig(true)).unwrap();
    assert_eq!(next.leases["y"].status, Status::Granted);
    assert_eq!(next.plan(&event, &Rig(true)), Err(Error::Stale));
    assert_eq!(
        next.plan(
            &Event::Renew {
                id: "x".into(),
                generation: 1,
                ttl_s: 10
            },
            &Rig(true)
        ),
        Err(Error::Stale)
    );
}

#[test]
fn unsafe_observations_only_drain_background() {
    for health in [
        Health::External,
        Health::Stale,
        Health::Unknown,
        Health::Hot,
    ] {
        let state = play(&[
            request("x", Profile::Background, "a"),
            request("y", Profile::Inference, "b"),
            Event::Observe {
                gpu: "a".into(),
                health,
            },
            Event::Observe {
                gpu: "b".into(),
                health,
            },
            Event::Verify {
                id: "x".into(),
                generation: 3,
            },
            request("z", Profile::Game, "a"),
        ]);
        assert_eq!(state.leases["x"].status, Status::Released);
        assert_eq!(state.leases["y"].status, Status::Granted);
        assert_eq!(state.leases["z"].reason, Reason::UnsafeDevice);
    }
}

#[test]
fn idempotency_does_not_extend_the_deadline() {
    let event = request("x", Profile::Game, "a");
    let state = play(&[event.clone(), Event::Advance { seconds: 5 }]);
    assert_eq!(state.plan(&event, &Rig(true)).unwrap(), state);
    assert_eq!(
        state.plan(&request("x", Profile::Media, "b"), &Rig(true)),
        Err(Error::Conflict)
    );
}

#[test]
fn priority_then_deadline_then_id_break_ties() {
    let mut short = request("z", Profile::Game, "a");
    if let Event::Request { request } = &mut short {
        request.ttl_s = 5;
    }
    let state = play(&[
        Event::Observe {
            gpu: "a".into(),
            health: Health::External,
        },
        request("media", Profile::Media, "a"),
        request("b", Profile::Game, "a"),
        request("a", Profile::Game, "a"),
        short,
        Event::Observe {
            gpu: "a".into(),
            health: Health::Ready,
        },
    ]);
    assert_eq!(state.leases["z"].status, Status::Granted);
    let next = state
        .plan(
            &Event::Release {
                id: "z".into(),
                generation: 6,
            },
            &Rig(true),
        )
        .unwrap()
        .plan(
            &Event::Verify {
                id: "z".into(),
                generation: 7,
            },
            &Rig(true),
        )
        .unwrap();
    assert_eq!(next.leases["a"].status, Status::Granted);
}

proptest! {
    #[test]
    fn arbitrary_interleavings_keep_groups_exclusive(ops in prop::collection::vec((0u8..10,0usize..8), 1..80)) {
        let mut state = play(&[]);
        for (op, index) in ops {
            let id = format!("job-{index}");
            let generation = state.leases.get(&id).map_or(0, |l| l.generation);
            let event = match op {
                0 => Event::Restart,
                1 => Event::Advance{seconds:3},
                2 => Event::Pause{paused:index%2==0},
                3 => Event::Release{id,generation},
                4 => Event::Verify{id,generation},
                5 => Event::Observe{gpu:"a".into(),health:if index%2==0 { Health::Ready } else { Health::External }},
                6 => Event::Renew{id,generation,ttl_s:15},
                _ => request(&id, if index%2==0 {Profile::Game} else {Profile::Background}, ["a","b","ab"][index%3]),
            };
            if let Ok(next) = state.plan(&event,&Rig(true)) { state = next; }
            for gpu in state.devices.keys() {
                let owners = state.leases.values().filter(|l| l.holds_devices() && l.request.gpus.contains(gpu));
                prop_assert!(owners.count() <= 1);
            }
            for l in state.leases.values().filter(|l| l.status == Status::Granted) {
                prop_assert!(l.expires_s > state.now_s);
                if l.request.profile == Profile::Background {
                    prop_assert!(!state.paused && l.request.gpus.iter().all(|g| state.devices[g].health == Health::Ready));
                }
            }
        }
    }
}

#[test]
fn loom_renew_and_release_share_a_single_fence() {
    use loom::sync::{Arc, Mutex};
    loom::model(|| {
        let state = Arc::new(Mutex::new(play(&[request("x", Profile::Game, "a")])));
        let tasks = [
            Event::Renew {
                id: "x".into(),
                generation: 1,
                ttl_s: 20,
            },
            Event::Release {
                id: "x".into(),
                generation: 1,
            },
        ]
        .map(|event| {
            let state = state.clone();
            loom::thread::spawn(move || {
                let mut guard = state.lock().unwrap();
                if let Ok(next) = guard.plan(&event, &Rig(false)) {
                    *guard = next;
                    true
                } else {
                    false
                }
            })
        });
        assert_eq!(
            tasks
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(|won| *won)
                .count(),
            1
        );
        assert_eq!(state.lock().unwrap().revision, 2);
    });
}
