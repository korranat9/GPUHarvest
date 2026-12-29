//! Pure, hypothetical 24-hour comparisons. No quotes, profiles or actions are live.
use crate::Health;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub tariff_milli_thb_kwh: u32,
    pub quote_age_s: u32,
    pub paused: bool,
    pub devices: Vec<Fixture>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    pub id: String,
    pub health: Health,
    pub current: Option<String>,
    pub dwell_s: u32,
    pub profiles: Vec<Profile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub gross_milli_thb_day: u32,
    pub fee_bps: u16,
    pub incremental_w: u16,
    pub switch_milli_thb: u32,
}

#[derive(Debug, Serialize)]
pub struct Estimate {
    pub name: String,
    pub fees_milli_thb: i64,
    pub energy_milli_thb: i64,
    pub transition_milli_thb: i64,
    pub net_milli_thb: i64,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Paused,
    Protected,
    StaleQuote,
    NonPositive,
    MinimumDwell,
    SmallGain,
    BestMargin,
}

#[derive(Debug, Serialize)]
pub struct Decision {
    pub device: String,
    pub selected: Option<String>,
    pub outcome: Outcome,
    pub estimates: Vec<Estimate>,
}

impl Profile {
    /// Hypothetical 24-hour estimate at a tariff in thousandths of a baht per kWh.
    pub fn estimate(&self, tariff: u32, running: bool) -> Estimate {
        // Round each expense up to a thousandth of a baht, never round up profit.
        let fees =
            (u64::from(self.gross_milli_thb_day) * u64::from(self.fee_bps)).div_ceil(10_000) as i64;
        let energy = (24 * u64::from(self.incremental_w) * u64::from(tariff)).div_ceil(1000) as i64;
        let transition = if running {
            0
        } else {
            i64::from(self.switch_milli_thb)
        };
        Estimate {
            name: self.name.clone(),
            fees_milli_thb: fees,
            energy_milli_thb: energy,
            transition_milli_thb: transition,
            net_milli_thb: i64::from(self.gross_milli_thb_day) - fees - energy - transition,
        }
    }
}

impl Scenario {
    pub fn evaluate(&self) -> Result<Vec<Decision>, &'static str> {
        let mut ids = BTreeSet::new();
        if self.devices.is_empty()
            || self
                .devices
                .iter()
                .any(|d| d.id.is_empty() || !ids.insert(&d.id))
        {
            return Err("expected unique device IDs");
        }
        self.devices
            .iter()
            .map(|device| self.compare(device))
            .collect()
    }

    fn compare(&self, device: &Fixture) -> Result<Decision, &'static str> {
        let mut estimates = vec![];
        let mut names = BTreeSet::new();
        for p in &device.profiles {
            if p.name.is_empty()
                || !names.insert(&p.name)
                || p.fee_bps > 10_000
                || p.incremental_w == 0
            {
                return Err("invalid profile, power or fees");
            }
            estimates.push(p.estimate(
                self.tariff_milli_thb_kwh,
                device.current.as_ref() == Some(&p.name),
            ));
        }
        estimates.sort_by(|a, b| {
            b.net_milli_thb
                .cmp(&a.net_milli_thb)
                .then_with(|| a.name.cmp(&b.name))
        });
        let current = device
            .current
            .as_ref()
            .map(|name| {
                estimates
                    .iter()
                    .find(|e| e.name == *name)
                    .ok_or("unknown current profile")
            })
            .transpose()?;
        let (choice, outcome) = if self.paused {
            (None, Outcome::Paused)
        } else if device.health != Health::Ready {
            (None, Outcome::Protected)
        } else if self.quote_age_s >= 600 {
            (None, Outcome::StaleQuote)
        } else if let Some(best) = estimates.first().filter(|e| e.net_milli_thb > 0) {
            // A losing profile never benefits from the dwell or gain exemptions.
            match current.filter(|e| e.net_milli_thb > 0 && e.name != best.name) {
                Some(old) if device.dwell_s < 600 => (Some(old), Outcome::MinimumDwell),
                Some(old)
                    if best.net_milli_thb - old.net_milli_thb <= 1000
                        || (best.net_milli_thb - old.net_milli_thb) * 100
                            <= old.net_milli_thb * 5 =>
                {
                    (Some(old), Outcome::SmallGain)
                }
                _ => (Some(best), Outcome::BestMargin),
            }
        } else {
            (None, Outcome::NonPositive)
        };
        Ok(Decision {
            device: device.id.clone(),
            selected: choice.map(|e| e.name.clone()),
            outcome,
            estimates,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Scenario {
        let profile = |name: &str, gross_milli_thb_day| Profile {
            name: name.into(),
            gross_milli_thb_day,
            fee_bps: 0,
            incremental_w: 100,
            switch_milli_thb: 0,
        };
        Scenario {
            tariff_milli_thb_kwh: 0,
            quote_age_s: 0,
            paused: false,
            devices: vec![Fixture {
                id: "sim-0".into(),
                health: Health::Ready,
                current: Some("A".into()),
                dwell_s: 600,
                profiles: vec![profile("A", 10000), profile("B", 12000)],
            }],
        }
    }

    #[test]
    fn protection_pause_and_stale_quotes_suppress_every_choice() {
        let mut s = fixture();
        for health in [
            Health::External,
            Health::Hot,
            Health::Stale,
            Health::Unknown,
        ] {
            s.devices[0].health = health;
            let results = s.evaluate().unwrap();
            assert_eq!(results[0].outcome, Outcome::Protected);
            assert!(results[0].selected.is_none());
        }
        s.devices[0].health = Health::Ready;
        s.quote_age_s = 600;
        assert_eq!(s.evaluate().unwrap()[0].outcome, Outcome::StaleQuote);
        s.quote_age_s = 599;
        s.paused = true;
        assert_eq!(s.evaluate().unwrap()[0].outcome, Outcome::Paused);
    }

    #[test]
    fn dwell_and_both_gain_thresholds_must_pass() {
        let mut s = fixture();
        s.devices[0].dwell_s = 599;
        assert_eq!(s.evaluate().unwrap()[0].outcome, Outcome::MinimumDwell);
        s.devices[0].dwell_s = 600;
        for (old, new, choice) in [
            (10_000, 11_000, "A"),
            (100_000, 105_000, "A"),
            (100_000, 105_001, "B"),
        ] {
            s.devices[0].profiles[0].gross_milli_thb_day = old;
            s.devices[0].profiles[1].gross_milli_thb_day = new;
            assert_eq!(s.evaluate().unwrap()[0].selected.as_deref(), Some(choice));
        }
    }

    #[test]
    fn costs_round_up_and_losses_bypass_dwell() {
        let mut s = fixture();
        s.devices[0].dwell_s = 0;
        s.tariff_milli_thb_kwh = 4301;
        let next = &mut s.devices[0].profiles[1];
        next.fee_bps = 101;
        next.switch_milli_thb = 500;
        let result = s.evaluate().unwrap();
        assert_eq!(result[0].selected.as_deref(), Some("B"));
        let best = &result[0].estimates[0];
        assert_eq!(best.energy_milli_thb, 10323);
        assert_eq!(best.fees_milli_thb, 122);
        assert_eq!(best.net_milli_thb, 1055);
        s.tariff_milli_thb_kwh = 5000;
        let result = s.evaluate().unwrap();
        assert_eq!(result[0].outcome, Outcome::NonPositive);
        assert!(result[0].selected.is_none());
    }

    #[test]
    fn invalid_or_ambiguous_profiles_fail_validation() {
        let mut s = fixture();
        s.devices[0].profiles[0].fee_bps = 10001;
        assert!(s.evaluate().is_err());
        let mut s = fixture();
        s.devices[0].profiles[1].name = "A".into();
        assert!(s.evaluate().is_err());
        let mut s = fixture();
        s.devices[0].current = Some("missing".into());
        assert!(s.evaluate().is_err());
    }
}
