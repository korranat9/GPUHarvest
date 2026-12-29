//! Bounded, deterministic playback of owner leases and fictional background work.
//! This module has no hardware, clock, database or process access.
use crate::simulator::{MINING, Simulator};
use anyhow::{Result, ensure};
use gpuharvest_core::{Event, Health, Profile, Request, Snapshot, Status, economics::Scenario};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const EXAMPLE: &str = include_str!("../../../examples/dry-run.json");
const IDLE_S: u64 = 300;
const DAY: i64 = 86400;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    pub actions: Vec<Action>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Advance {
        seconds: u32,
    },
    Reserve {
        profile: Profile,
        gpus: Vec<String>,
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
    Pause {
        paused: bool,
    },
    Quote {
        revenue_percent: u32,
        target: Option<String>,
    },
    Tariff {
        milli_thb_kwh: u32,
    },
    Restart,
}

#[derive(Default, Serialize)]
pub struct Ledger {
    pub running_s: u64,
    pub energy_ws: u64,
    pub gross_micro_thb: i64,
    pub fees_micro_thb: i64,
    pub energy_micro_thb: i64,
    pub startup_micro_thb: i64,
    pub net_micro_thb: i64,
}

// Accumulate daily rates times seconds before rounding. Splitting a time step
// into smaller actions must never change the balance.
#[derive(Default)]
struct Accumulator {
    running_s: u64,
    energy_ws: u64,
    gross: i64,
    fees: i64,
    energy: i64,
    startup: i64,
}
impl Accumulator {
    fn ledger(&self) -> Ledger {
        let gross = self.gross * 1000 / DAY;
        let fees = (self.fees * 1000 + DAY - 1) / DAY;
        let energy = (self.energy * 1000 + DAY - 1) / DAY;
        let startup = self.startup * 1000;
        Ledger {
            running_s: self.running_s,
            energy_ws: self.energy_ws,
            gross_micro_thb: gross,
            fees_micro_thb: fees,
            energy_micro_thb: energy,
            startup_micro_thb: startup,
            net_micro_thb: gross - fees - energy - startup,
        }
    }
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Card {
    pub id: String,
    pub work: Option<String>,
    pub health: Health,
    pub state: &'static str,
    pub reason: String,
    pub wait_s: u64,
}

#[derive(Serialize)]
pub struct Frame {
    pub at_s: u64,
    pub action: String,
    pub cards: Vec<Card>,
}

#[derive(Serialize)]
pub struct Report {
    pub snapshot: Snapshot,
    pub history: Vec<Frame>,
    pub ledger: BTreeMap<String, Ledger>,
    pub tariff_milli_thb_kwh: u32,
    pub revenue_percent: u32,
    pub target: Option<String>,
    pub quote_age_s: u32,
}

struct Session {
    state: Snapshot,
    market: Scenario,
    quote_at: u64,
    target: Option<String>,
    revenue_percent: u32,
    // Only leases issued by this session have a synthetic profile.
    assignments: BTreeMap<String, String>,
    eligible_at: BTreeMap<String, u64>,
    accounts: BTreeMap<String, Accumulator>,
    history: Vec<Frame>,
}

pub fn run(script: &Script) -> Result<Report> {
    ensure!(
        script.actions.len() <= 64,
        "a replay can contain up to 64 actions"
    );
    let state = Snapshot::new(&Simulator);
    let mut session = Session {
        eligible_at: state.devices.keys().map(|g| (g.clone(), IDLE_S)).collect(),
        accounts: state
            .devices
            .keys()
            .map(|g| (g.clone(), Accumulator::default()))
            .collect(),
        state,
        market: serde_json::from_str(MINING)?,
        quote_at: 0,
        target: None,
        revenue_percent: 100,
        assignments: BTreeMap::new(),
        history: vec![],
    };
    // A standalone comparison has incumbents. A new session has no grants.
    for device in &mut session.market.devices {
        device.current = None;
        device.dwell_s = 0;
    }
    session.reconcile("Start".into())?;
    for action in &script.actions {
        session.step(action)?;
    }
    Ok(Report {
        snapshot: session.state,
        history: session.history,
        ledger: session
            .accounts
            .into_iter()
            .map(|(id, a)| (id, a.ledger()))
            .collect(),
        tariff_milli_thb_kwh: session.market.tariff_milli_thb_kwh,
        revenue_percent: session.revenue_percent,
        target: session.target,
        quote_age_s: session.market.quote_age_s,
    })
}

impl Session {
    fn apply(&mut self, event: Event) -> Result<()> {
        self.state = self.state.plan(&event, &Simulator)?;
        Ok(())
    }

    fn step(&mut self, action: &Action) -> Result<()> {
        let label = match action {
            Action::Advance { seconds } => return self.advance(*seconds),
            Action::Reserve { profile, gpus } => {
                ensure!(
                    *profile != Profile::Background,
                    "only owner requests can be submitted"
                );
                let id = format!("owner-{}", self.state.revision + 1);
                self.apply(Event::Request {
                    request: Request {
                        id,
                        profile: *profile,
                        gpus: gpus.clone(),
                        memory_mib: 8192,
                        ttl_s: 1800,
                    },
                })?;
                format!("Request {profile:?} on {}", gpus.join(" + "))
            }
            Action::Release { id, generation } => {
                self.apply(Event::Release {
                    id: id.clone(),
                    generation: *generation,
                })?;
                format!("Release {id}")
            }
            Action::Verify { id, generation } => {
                self.apply(Event::Verify {
                    id: id.clone(),
                    generation: *generation,
                })?;
                format!("Confirm {id} stopped")
            }
            Action::Observe { gpu, health } => {
                self.apply(Event::Observe {
                    gpu: gpu.clone(),
                    health: *health,
                })?;
                format!("{gpu} · {health:?}")
            }
            Action::Pause { paused } => {
                self.apply(Event::Pause { paused: *paused })?;
                if *paused {
                    "Pause".into()
                } else {
                    "Resume".into()
                }
            }
            Action::Restart => {
                self.apply(Event::Restart)?;
                self.eligible_at
                    .values_mut()
                    .for_each(|v| *v = self.state.now_s + IDLE_S);
                "Restart".into()
            }
            Action::Quote {
                revenue_percent,
                target,
            } => {
                ensure!(
                    target.as_ref().is_none_or(|name| self
                        .market
                        .devices
                        .iter()
                        .all(|d| d.profiles.iter().any(|p| &p.name == name))),
                    "unknown quote target"
                );
                self.target = target.clone();
                ensure!(
                    *revenue_percent <= 500,
                    "quote must be between 0 and 500 percent"
                );
                self.quote_at = self.state.now_s;
                self.revenue_percent = *revenue_percent;
                let base: Scenario = serde_json::from_str(MINING)?;
                self.market.devices = base.devices;
                for d in &mut self.market.devices {
                    for p in &mut d.profiles {
                        if target.as_ref().is_none_or(|name| name == &p.name) {
                            p.gross_milli_thb_day = (p.gross_milli_thb_day * revenue_percent) / 100;
                        }
                    }
                }
                format!(
                    "Refresh {} · {revenue_percent}%",
                    target.as_deref().unwrap_or("both")
                )
            }
            Action::Tariff { milli_thb_kwh } => {
                ensure!(*milli_thb_kwh <= 1_000_000, "tariff exceeds 1000 THB/kWh");
                self.market.tariff_milli_thb_kwh = *milli_thb_kwh;
                format!(
                    "Tariff · {}.{:03} THB/kWh",
                    milli_thb_kwh / 1000,
                    milli_thb_kwh % 1000
                )
            }
        };
        self.reconcile(label)
    }

    fn advance(&mut self, seconds: u32) -> Result<()> {
        ensure!(
            (1..=3600).contains(&seconds),
            "advance by 1 to 3600 seconds"
        );
        let end = self.state.now_s + u64::from(seconds);
        // Split on every policy boundary. A large time jump cannot earn past a
        // stale quote, skip a release deadline or postpone an eligible start.
        while self.state.now_s < end {
            let now = self.state.now_s;
            let next = self
                .state
                .leases
                .values()
                .filter(|l| l.status != Status::Released)
                .flat_map(|l| [l.expires_s, l.granted_s.unwrap_or(0) + 600])
                .chain(self.eligible_at.values().copied())
                .chain([self.quote_at + 600, end])
                .filter(|t| *t > now && *t <= end)
                .min()
                .unwrap_or(end);
            let elapsed = next - now;
            self.accrue(elapsed);
            self.apply(Event::Advance {
                seconds: elapsed as u32,
            })?;
            self.reconcile(format!("+{elapsed} s"))?;
        }
        Ok(())
    }

    fn accrue(&mut self, seconds: u64) {
        for lease in self.state.leases.values().filter(|l| l.holds_devices()) {
            let Some(profile) = self.assignments.get(&lease.request.id) else {
                continue;
            };
            let gpu = &lease.request.gpus[0];
            let device = self.market.devices.iter().find(|d| &d.id == gpu).unwrap();
            let p = device.profiles.iter().find(|p| &p.name == profile).unwrap();
            let estimate = p.estimate(self.market.tariff_milli_thb_kwh, true);
            let account = self.accounts.get_mut(gpu).unwrap();
            // Assume full power until confirmed stopped, no revenue while draining.
            account.energy_ws += u64::from(p.incremental_w) * seconds;
            account.energy += estimate.energy_milli_thb * seconds as i64;
            if lease.status == Status::Granted {
                account.running_s += seconds;
                account.gross += i64::from(p.gross_milli_thb_day) * seconds as i64;
                account.fees += estimate.fees_milli_thb * seconds as i64;
            }
        }
    }

    fn reconcile(&mut self, action: String) -> Result<()> {
        let now = self.state.now_s;
        self.market.quote_age_s = (now - self.quote_at) as u32;
        self.market.paused = self.state.paused;
        for d in &mut self.market.devices {
            d.health = self.state.devices[&d.id].health;
            let active = self
                .state
                .leases
                .values()
                .find(|l| l.status == Status::Granted && l.request.gpus.contains(&d.id));
            d.current = active
                .and_then(|l| self.assignments.get(&l.request.id))
                .cloned();
            d.dwell_s = active
                .and_then(|l| l.granted_s)
                .map_or(0, |t| (now - t) as u32);
        }
        let decisions = self.market.evaluate().map_err(anyhow::Error::msg)?;
        let mut cards = Vec::new();
        for decision in decisions {
            let gpu = decision.device;
            let health = self.state.devices[&gpu].health;
            let holder = self
                .state
                .leases
                .values()
                .find(|l| l.holds_devices() && l.request.gpus.contains(&gpu))
                .cloned();
            let reserved = self
                .state
                .leases
                .values()
                .any(|l| l.status == Status::Pending && l.request.gpus.contains(&gpu));
            let mut card = Card {
                id: gpu.clone(),
                health,
                work: None,
                state: "idle",
                reason: String::new(),
                wait_s: 0,
            };
            let blocked = reserved || health != Health::Ready || self.state.paused;
            if blocked
                || holder.as_ref().is_some_and(|l| {
                    l.status != Status::Granted || l.request.profile != Profile::Background
                })
            {
                self.eligible_at.insert(gpu.clone(), now + IDLE_S);
            }
            if let Some(l) = holder {
                let id = l.request.id;
                let profile = self.assignments.get(&id).cloned();
                card.work = profile
                    .clone()
                    .or_else(|| Some(format!("{:?}", l.request.profile)));
                if l.status != Status::Granted {
                    card.state = "draining";
                    card.reason = format!("{:?}", l.reason);
                } else if let Some(name) = profile {
                    if decision.selected.as_ref() != Some(&name) {
                        self.apply(Event::Release {
                            id,
                            generation: l.generation,
                        })?;
                        self.eligible_at.insert(gpu.clone(), now + IDLE_S);
                        card.state = "draining";
                        card.reason = if decision.selected.is_some() {
                            "Switch".into()
                        } else {
                            format!("{:?}", decision.outcome)
                        };
                    } else {
                        card.state = "running";
                        card.reason = format!("{:?}", decision.outcome);
                    }
                } else {
                    card.state = "owner";
                    card.reason = "Protected".into();
                }
            } else if blocked || decision.selected.is_none() {
                card.reason = if reserved {
                    "Reserved".into()
                } else {
                    format!("{:?}", decision.outcome)
                };
            } else if now < self.eligible_at[&gpu] {
                card.state = "waiting";
                card.wait_s = self.eligible_at[&gpu] - now;
                card.reason = "IdleDelay".into();
            } else if let Some(name) = decision.selected {
                let id = format!("job-{}", self.state.revision + 1);
                self.apply(Event::Request {
                    request: Request {
                        id: id.clone(),
                        profile: Profile::Background,
                        gpus: vec![gpu.clone()],
                        memory_mib: 4096,
                        ttl_s: 86400,
                    },
                })?;
                ensure!(
                    self.state.leases[&id].status == Status::Granted,
                    "unexpected lease conflict"
                );
                self.assignments.insert(id, name.clone());
                let estimate = decision.estimates.iter().find(|p| p.name == name).unwrap();
                self.accounts.get_mut(&gpu).unwrap().startup += estimate.transition_milli_thb;
                card.state = "running";
                card.work = Some(name);
                card.reason = format!("{:?}", decision.outcome);
            }
            cards.push(card);
        }
        self.history.push(Frame {
            at_s: now,
            action,
            cards,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpuharvest_core::Status::{Draining, Granted, Pending, Verifying};

    fn advance(seconds: u32) -> Action {
        Action::Advance { seconds }
    }
    fn play(actions: Vec<Action>) -> Report {
        run(&Script { actions }).unwrap()
    }

    #[test]
    fn example_requires_both_confirmations_then_clear_time_and_a_new_quote() {
        let mut script: Script = serde_json::from_str(EXAMPLE).unwrap();
        let expected = run(&script).unwrap();
        assert_eq!(
            expected
                .history
                .last()
                .unwrap()
                .cards
                .iter()
                .filter(|c| c.state == "running")
                .count(),
            2
        );
        script.actions.truncate(9);
        let expired = run(&script).unwrap();
        assert!(
            expired
                .history
                .last()
                .unwrap()
                .cards
                .iter()
                .all(|c| c.reason == "StaleQuote")
        );
        script.actions.truncate(8);
        let waiting = run(&script).unwrap();
        assert!(
            waiting
                .history
                .last()
                .unwrap()
                .cards
                .iter()
                .all(|c| c.wait_s == IDLE_S)
        );
        script.actions.truncate(5);
        let owner = run(&script).unwrap();
        assert_eq!(owner.snapshot.leases["owner-5"].status, Granted);
        assert_eq!(
            owner
                .snapshot
                .leases
                .values()
                .filter(|l| l.holds_devices())
                .count(),
            1
        );
        script.actions.truncate(4);
        let pending = run(&script).unwrap();
        assert_eq!(pending.snapshot.leases["owner-5"].status, Pending);
        assert_eq!(pending.snapshot.leases["job-3"].status, Draining);
        assert_eq!(pending.history.last().unwrap().cards[0].reason, "Reserved");
    }

    #[test]
    fn stale_quote_stops_accrual_mid_jump_and_charges_until_confirmed() {
        let long = play(vec![advance(900)]);
        let parts = play(vec![
            advance(100),
            advance(200),
            advance(130),
            advance(170),
            advance(300),
        ]);
        assert_eq!(
            serde_json::to_value(&long.ledger).unwrap(),
            serde_json::to_value(&parts.ledger).unwrap()
        );
        let balance = &long.ledger["sim-0"];
        assert_eq!(balance.running_s, 300);
        assert_eq!(balance.energy_ws, 140 * 600);
        assert_eq!(balance.startup_micro_thb, 500000);
        assert_eq!(long.snapshot.leases["job-2"].status, Draining);
        assert_eq!(
            balance.net_micro_thb,
            balance.gross_micro_thb
                - balance.fees_micro_thb
                - balance.energy_micro_thb
                - balance.startup_micro_thb
        );
    }

    #[test]
    fn pause_survives_restart_and_old_confirmations_are_fenced() {
        let mut script = Script {
            actions: vec![
                advance(300),
                Action::Pause { paused: true },
                Action::Restart,
            ],
        };
        let report = run(&script).unwrap();
        assert!(report.snapshot.paused);
        assert_eq!(report.snapshot.leases["job-2"].status, Verifying);
        script.actions.push(Action::Verify {
            id: "job-2".into(),
            generation: 4,
        });
        assert!(run(&script).is_err());
    }

    #[test]
    fn a_single_device_fault_does_not_interrupt_the_other_job() {
        for health in [
            Health::External,
            Health::Hot,
            Health::Stale,
            Health::Unknown,
        ] {
            let report = play(vec![
                advance(300),
                Action::Observe {
                    gpu: "sim-0".into(),
                    health,
                },
                advance(60),
            ]);
            assert_eq!(report.snapshot.leases["job-2"].status, Draining);
            assert_eq!(report.ledger["sim-0"].running_s, 0);
            assert_eq!(report.snapshot.leases["job-3"].status, Granted);
            assert_eq!(report.ledger["sim-1"].running_s, 60);
        }
    }

    #[test]
    fn a_tariff_increase_cannot_reprice_the_past_or_bypass_verification() {
        let baseline = play(vec![advance(360)]);
        let report = play(vec![
            advance(360),
            Action::Tariff {
                milli_thb_kwh: 10000,
            },
            Action::Tariff {
                milli_thb_kwh: 4300,
            },
            Action::Quote {
                revenue_percent: 125,
                target: None,
            },
        ]);
        assert_eq!(
            report.ledger["sim-0"].net_micro_thb,
            baseline.ledger["sim-0"].net_micro_thb
        );
        assert!(
            report
                .snapshot
                .leases
                .values()
                .all(|l| l.status == Draining)
        );
    }

    #[test]
    fn switch_requires_dwell_then_a_fenced_stop_and_fresh_reassessment() {
        let boost = || Action::Quote {
            revenue_percent: 125,
            target: Some("Amber".into()),
        };
        let mut script = Script {
            actions: vec![advance(360), boost()],
        };
        let early = run(&script).unwrap();
        assert_eq!(
            early.history.last().unwrap().cards[0].reason,
            "MinimumDwell"
        );
        script.actions.push(advance(540));
        let switch = run(&script).unwrap();
        assert_eq!(switch.history.last().unwrap().cards[0].reason, "Switch");
        let old = &switch.snapshot.leases["job-2"];
        assert_eq!(old.status, Draining);
        script.actions.extend([
            Action::Verify {
                id: old.request.id.clone(),
                generation: old.generation,
            },
            boost(),
            advance(300),
        ]);
        let replaced = run(&script).unwrap();
        let cards = &replaced.history.last().unwrap().cards;
        assert_eq!(cards[0].work.as_deref(), Some("Amber"));
        assert_eq!(replaced.ledger["sim-0"].startup_micro_thb, 850000);
        assert_eq!(replaced.snapshot.leases["job-3"].status, Granted);
    }

    #[test]
    fn reject_background_injection_and_excessive_work() {
        for actions in [
            vec![Action::Reserve {
                profile: Profile::Background,
                gpus: vec!["sim-0".into()],
            }],
            vec![advance(3601)],
            vec![Action::Quote {
                revenue_percent: 501,
                target: None,
            }],
            (0..65).map(|_| advance(1)).collect(),
        ] {
            assert!(run(&Script { actions }).is_err());
        }
    }
}
