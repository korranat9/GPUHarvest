//! Read-only counterfactuals over a single validated observation.
mod backtest;
use super::*;
pub(super) use backtest::Archive;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    draft: Settings,
    assume_free: bool,
}

#[derive(Clone)]
pub(super) struct Snapshot {
    deadline: u64,
    quote_s: u64,
    cards: Vec<(u32, Health, Vec<Profile>)>,
}
impl From<&View> for Snapshot {
    fn from(v: &View) -> Self {
        Self {
            deadline: v.valid_until_ms,
            quote_s: v.quote.bitkub_date_s.min(v.quote.nicehash_date_s),
            cards: v
                .rows
                .iter()
                .map(|r| (r.index, r.health, r.profiles.clone()))
                .collect(),
        }
    }
}

#[derive(Default)]
struct Amount {
    gross: i64,
    fees: i64,
    energy: i64,
    minutes: u64,
    watt_minutes: u64,
}
impl Amount {
    fn net(&self) -> i64 {
        self.gross - self.fees - self.energy
    }
    fn report(&self) -> Value {
        let thb = |n: i64| n as f64 / 1_440_000.0;
        json!({"gross":thb(self.gross),"fees":thb(self.fees),"energy":thb(self.energy),"net":thb(self.net()),"gpu_minutes":self.minutes,"kwh":self.watt_minutes as f64/60000.0})
    }
}

fn step(
    cards: &[(u32, Health, Vec<Profile>)],
    settings: &Settings,
    at: u64,
    minute: u32,
    free: bool,
    running: &mut BTreeMap<u32, (String, u32)>,
    total: &mut Amount,
) -> Result<()> {
    let price = settings.price(at);
    for (id, health, profiles) in cards {
        if *health != Health::Ready && !(free && *health == Health::External) {
            continue;
        }
        let mut choices = profiles.clone();
        if settings.restrict(*id, at, price, &mut choices).is_some() || choices.is_empty() {
            running.remove(id);
            continue;
        }
        let current = running
            .get(id)
            .filter(|(name, _)| choices.iter().any(|p| p.name == *name));
        let device = Fixture {
            id: id.to_string(),
            health: Health::Ready,
            current: current.map(|v| v.0.clone()),
            dwell_s: current.map_or(0, |v| (minute - v.1) * 60),
            profiles: choices,
        };
        let mut result = Scenario {
            devices: vec![device],
            tariff_milli_thb_kwh: price,
            quote_age_s: 0,
            paused: false,
        }
        .evaluate()
        .map_err(anyhow::Error::msg)?;
        let Some(name) = result.remove(0).selected else {
            running.remove(id);
            continue;
        };
        let p = profiles
            .iter()
            .find(|p| p.name == name)
            .context("missing forecast profile")?;
        let estimate = p.estimate(price, true);
        total.gross += i64::from(p.gross_milli_thb_day);
        total.energy += estimate.energy_milli_thb;
        total.fees += estimate.fees_milli_thb;
        total.minutes += 1;
        total.watt_minutes += u64::from(p.incremental_w);
        let since = current.filter(|v| v.0 == name).map_or(minute, |v| v.1);

        running.insert(*id, (name, since));
    }
    Ok(())
}

fn project(snapshot: &Snapshot, settings: &Settings, start: u64, free: bool) -> Result<Value> {
    let mut hours = Vec::new();
    let mut total = Amount::default();
    let mut running = BTreeMap::<u32, (String, u32)>::new();
    let mut windows = Vec::new();
    let mut peaks = Vec::new();
    let mut best = 0;
    for minute in 0..1440u32 {
        let at = start + u64::from(minute) * 60_000;

        if settings.is_peak(at) {
            extend(&mut peaks, minute);
        }
        let before = total.net();

        step(
            &snapshot.cards,
            settings,
            at,
            minute,
            free,
            &mut running,
            &mut total,
        )?;
        let margin = total.net() - before;
        if minute % 60 == 0 {
            hours.push(0i64);
        }
        hours[(minute / 60) as usize] += margin;
        if margin > best {
            best = margin;
            windows.clear();
        }
        if best > 0 && margin == best {
            extend(&mut windows, minute);
        }
    }
    let hours: Vec<_> = hours.into_iter().map(|n| n as f64 / 1_440_000.0).collect();
    Ok(json!({
        "total":total.report(),
        "hours":hours,
        "best":windows,
        "peaks":peaks,
        "best_hourly_thb":best as f64/24000.0
    }))
}

fn extend(intervals: &mut Vec<(u32, u32)>, minute: u32) {
    match intervals.last_mut() {
        Some((_, end)) if *end == minute => *end += 1,
        _ => intervals.push((minute, minute + 1)),
    }
}

pub(super) async fn compare(
    snapshot: Snapshot,
    baseline: Settings,
    request: Request,
    fee: u16,
) -> Result<Json<Value>, StatusCode> {
    if !request.draft.valid() {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let now = clock();
    if now >= snapshot.deadline {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let start = now.div_ceil(60000) * 60000;
    tokio::task::spawn_blocking(move || {
        let run = |s: &Settings| {
            project(&snapshot, s, start, request.assume_free)
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
        };
        let protected = snapshot
            .cards
            .iter()
            .filter(|(_, h, _)| *h != Health::Ready)
            .count();
        Ok(Json(json!({
            "start":start,
            "quote_s":snapshot.quote_s,
            "fee_bps":fee,
            "assume_free":request.assume_free,
            "protected":protected,
            "current":run(&baseline)?,
            "draft":run(&request.draft)?
        })))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot() -> Snapshot {
        let profile = Profile {
            name: "Test".into(),
            gross_milli_thb_day: 24000,
            fee_bps: 1000,
            incremental_w: 100,
            switch_milli_thb: 0,
        };
        Snapshot {
            deadline: clock() + 3000,
            quote_s: 0,
            cards: vec![
                (0, Health::External, vec![profile.clone()]),
                (1, Health::Hot, vec![profile]),
            ],
        }
    }
    #[test]
    fn identical_rates_respect_protection_fees_and_energy() -> Result<()> {
        let snap = snapshot();
        let s = Settings::default();
        let live = project(&snap, &s, 0, false)?;
        assert_eq!(live["total"]["gpu_minutes"], 0);
        assert_eq!(live["best"], json!([]));
        let r = project(&snap, &s, 0, true)?;
        assert_eq!(r["total"]["gpu_minutes"], 1440);
        assert_eq!(r["total"]["kwh"], 2.4);
        assert_eq!(r["total"]["net"], 11.28);
        assert_eq!(r["best"], json!([[0, 1440]]));
        assert_eq!(r["hours"].as_array().unwrap().len(), 24);
        Ok(())
    }
    #[test]
    fn partial_peak_hour_splits_recommendations_and_preserves_baseline() -> Result<()> {
        let snap = snapshot();
        let mut s = serde_json::to_value(Settings::default())?;
        s["peak_price"] = json!(10000);
        s["peak"] = json!({"enabled":true,"start":450,"end":525,"days":[true,true,true,true,true,true,true]});
        let draft = serde_json::from_value(s)?;
        let r = project(&snap, &draft, 0, true)?;
        assert_eq!(r["best"], json!([[0, 30], [105, 1440]]));
        assert_eq!(r["peaks"], json!([[30, 105]]));
        assert_eq!(r["hours"][0], 0.235);
        assert_eq!(r["hours"][1], 0.1175);
        assert_eq!(r["total"]["gpu_minutes"], 1365);
        assert_eq!(
            project(&snap, &Settings::default(), 0, true)?["total"]["gpu_minutes"],
            1440
        );
        Ok(())
    }
}
