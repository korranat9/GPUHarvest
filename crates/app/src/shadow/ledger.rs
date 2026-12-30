//! A checkpoint and its assignment changes commit together. Rate anchors are
//! intentionally process-local so a restart cannot bill the offline interval.
use super::{Change, Planner, View};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    path::Path,
};

#[derive(Default, Serialize, Deserialize)]
struct Total {
    gpu_ms: u64,
    watt_ms: u128,
    // Daily milli-THB multiplied by milliseconds. Round only for presentation.
    gross: u128,
    fees: u128,
    energy: u128,
}

const DAY: u64 = 86_400_000;
const ICT: u64 = 7 * 3_600_000;

impl Total {
    fn merge(&mut self, other: &Total) -> Result<()> {
        let elapsed = self
            .gpu_ms
            .checked_add(other.gpu_ms)
            .context("runtime overflow")?;
        self.accumulate(other, 1)?;
        self.gpu_ms = elapsed;
        Ok(())
    }

    fn add(&mut self, rate: &Self, ms: u64) -> Result<()> {
        self.gpu_ms = self.gpu_ms.checked_add(ms).context("runtime overflow")?;
        self.accumulate(rate, ms)
    }

    fn accumulate(&mut self, rate: &Self, ms: u64) -> Result<()> {
        let accumulate = |a: u128, b: u128| {
            b.checked_mul(ms.into())
                .and_then(|v| a.checked_add(v))
                .context("ledger overflow")
        };
        self.watt_ms = accumulate(self.watt_ms, rate.watt_ms)?;
        self.gross = accumulate(self.gross, rate.gross)?;
        self.fees = accumulate(self.fees, rate.fees)?;
        self.energy = accumulate(self.energy, rate.energy)?;
        Ok(())
    }

    fn report(&self) -> serde_json::Value {
        let thb = |value: u128| value as f64 / 86_400_000_000.0;
        serde_json::json!({
            "gpu_ms":self.gpu_ms,"kwh":self.watt_ms as f64/3_600_000_000.0,
            "gross_thb":thb(self.gross),"fees_thb":thb(self.fees),
            "energy_thb":thb(self.energy),"net_thb":thb(self.gross)-thb(self.fees)-thb(self.energy)
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    port: u16,
    saved_ms: u64,
    running: BTreeMap<u32, (String, u64)>,
    devices: BTreeMap<u32, Total>,
    total: Total,
}

struct Anchor {
    sequence: u64,
    start: u64,
    expiry: u64,
    rates: BTreeMap<u32, Total>,
}

pub(super) struct Ledger {
    _lock: File,
    pub pool: SqlitePool,
    state: State,
    anchor: Option<Anchor>,
    pub recent: VecDeque<Change>,
    restored: Option<u64>,
    pending: BTreeMap<i64, Total>,
}

pub(super) async fn history(pool: &SqlitePool, before: i64) -> Result<Vec<(i64, Change)>> {
    let rows = sqlx::query_as::<_, (i64, String)>(
        "SELECT id, body FROM shadow_changes WHERE id < ? ORDER BY id DESC LIMIT 32",
    )
    .bind(before)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|(id, body)| Ok((id, serde_json::from_str(&body)?)))
        .collect()
}

impl Ledger {
    pub async fn open(path: &Path, port: u16) -> Result<Self> {
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        drop(file);
        let path = path.canonicalize()?;
        let mut lock_path = path.as_os_str().to_owned();
        lock_path.push("-lock");
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock().context("shadow ledger already in use")?;
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(path)
                    .journal_mode(SqliteJournalMode::Wal)
                    .synchronous(SqliteSynchronous::Full),
            )
            .await?;
        let mut tx = pool.begin().await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS shadow_state_v1 (id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL)").execute(&mut *tx).await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS shadow_changes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)").execute(&mut *tx).await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS shadow_days (day INTEGER PRIMARY KEY, body TEXT NOT NULL)",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS shadow_tariff (id INTEGER PRIMARY KEY CHECK(id=1), price INTEGER NOT NULL CHECK(price BETWEEN 0 AND 1000000))").execute(&mut *tx).await?;
        let body: Option<String> =
            sqlx::query_scalar("SELECT body FROM shadow_state_v1 WHERE id=1")
                .fetch_optional(&mut *tx)
                .await?;
        let state: State = match body {
            Some(json) => serde_json::from_str(&json).context("invalid shadow checkpoint")?,
            None => {
                let initial = State {
                    port,
                    ..State::default()
                };
                sqlx::query("INSERT INTO shadow_state_v1 VALUES(1,?)")
                    .bind(serde_json::to_string(&initial)?)
                    .execute(&mut *tx)
                    .await?;
                initial
            }
        };
        ensure!(
            state.port == port,
            "monitor port changed, use a separate --ledger"
        );
        tx.commit().await?;
        let recent = history(&pool, i64::MAX)
            .await?
            .into_iter()
            .map(|(_, c)| c)
            .collect();
        let restored = (state.saved_ms != 0).then_some(state.saved_ms);
        Ok(Self {
            _lock: lock,
            pool,
            state,
            anchor: None,
            recent,
            restored,
            pending: BTreeMap::new(),
        })
    }

    pub fn restore(&self, now: u64) -> Planner {
        let mut planner = Planner::default();
        for (&id, (name, since)) in &self.state.running {
            let elapsed = self.state.saved_ms.saturating_sub(*since).min(600_000);
            planner
                .running
                .insert(id, (name.clone(), now.saturating_sub(elapsed)));
        }
        planner
    }

    fn accrue(&mut self, view: Option<&View>, now: u64, transition: bool) -> Result<bool> {
        let Some(v) = view else {
            self.anchor = None;
            return Ok(false);
        };
        let mut rates = BTreeMap::new();
        for row in &v.rows {
            if let Some(name) = &row.decision.selected {
                let e = row
                    .decision
                    .estimates
                    .iter()
                    .find(|e| e.name == *name)
                    .context("missing selected rate")?;
                rates.insert(
                    row.index,
                    Total {
                        gross: (e.net_milli_thb
                            + e.energy_milli_thb
                            + e.fees_milli_thb
                            + e.transition_milli_thb)
                            .try_into()?,
                        fees: e.fees_milli_thb.try_into()?,
                        energy: e.energy_milli_thb.try_into()?,
                        watt_ms: row.selected_w.context("missing power")?.into(),
                        gpu_ms: 0,
                    },
                );
            }
        }
        let mut start = now;
        let mut changed = false;
        if let Some(prev) = self.anchor.take() {
            if prev.sequence == v.sequence {
                // A repeated sample is not a new interval.
                if !transition {
                    self.anchor = Some(prev);
                    return Ok(false);
                }
            } else if prev.sequence.checked_add(1) == Some(v.sequence)
                && now < prev.expiry
                && now >= prev.start
            {
                let ms = now - prev.start;
                for (id, rate) in prev.rates {
                    self.state.devices.entry(id).or_default().add(&rate, ms)?;
                    self.state.total.add(&rate, ms)?;
                    split_days(&mut self.pending, prev.start, now, &rate)?;
                    changed = true;
                }
            }
            start = start.max(prev.start);
        }
        self.anchor = Some(Anchor {
            sequence: v.sequence,
            start,
            expiry: v.valid_until_ms,
            rates,
        });
        Ok(changed)
    }

    pub async fn save(
        &mut self,
        planner: &mut Planner,
        view: Option<&View>,
        now: u64,
    ) -> Result<()> {
        let billed = self.accrue(view, now, !planner.changes.is_empty())?;
        if !billed
            && self.pending.is_empty()
            && planner.changes.is_empty()
            && self.state.saved_ms != 0
            && self.state.running == planner.running
        {
            return Ok(());
        }
        self.state.running.clone_from(&planner.running);
        self.state.saved_ms = now;
        let mut tx = self.pool.begin().await?;
        for (day, delta) in std::mem::take(&mut self.pending) {
            let raw: Option<String> =
                sqlx::query_scalar("SELECT body FROM shadow_days WHERE day=?")
                    .bind(day)
                    .fetch_optional(&mut *tx)
                    .await?;
            let mut total: Total = raw
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default();
            total.merge(&delta)?;
            sqlx::query("INSERT OR REPLACE INTO shadow_days VALUES(?,?)")
                .bind(day)
                .bind(serde_json::to_string(&total)?)
                .execute(&mut *tx)
                .await?;
        }
        for c in planner.changes.iter().rev() {
            sqlx::query("INSERT INTO shadow_changes(body) VALUES(?)")
                .bind(serde_json::to_string(c)?)
                .execute(&mut *tx)
                .await?;
        }
        let updated = sqlx::query("UPDATE shadow_state_v1 SET body=? WHERE id=1")
            .bind(serde_json::to_string(&self.state)?)
            .execute(&mut *tx)
            .await?;
        ensure!(updated.rows_affected() == 1, "missing checkpoint");
        tx.commit().await?;
        while let Some(c) = planner.changes.pop_back() {
            self.recent.push_front(c);
        }
        self.recent.truncate(32);
        Ok(())
    }

    pub fn summary(&self) -> serde_json::Value {
        let devices: BTreeMap<_, _> = self
            .state
            .devices
            .iter()
            .map(|(id, t)| (*id, t.report()))
            .collect();
        serde_json::json!({"saved_ms":self.state.saved_ms,"restored_ms":self.restored,"total":self.state.total.report(),"devices":devices})
    }
}

fn split_days(days: &mut BTreeMap<i64, Total>, start: u64, end: u64, rate: &Total) -> Result<()> {
    let mut cursor = start.checked_add(ICT).context("invalid time")?;
    let stop = end.checked_add(ICT).context("invalid time")?;
    while cursor < stop {
        let day = cursor / DAY;
        let next = stop.min((day + 1).saturating_mul(DAY));
        days.entry(day as i64)
            .or_default()
            .add(rate, next - cursor)?;
        cursor = next;
    }
    Ok(())
}

pub(super) async fn reports(pool: &SqlitePool) -> Result<serde_json::Value> {
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT date(day*86400,'unixepoch'),body FROM shadow_days ORDER BY day",
    )
    .fetch_all(pool)
    .await?;
    let mut daily = BTreeMap::new();
    let mut monthly = BTreeMap::<String, Total>::new();
    for (date, body) in rows {
        let t: Total = serde_json::from_str(&body)?;
        monthly.entry(date[..7].to_owned()).or_default().merge(&t)?;
        daily.insert(date, t.report());
    }
    let monthly: BTreeMap<_, _> = monthly
        .into_iter()
        .map(|(month, t)| (month, t.report()))
        .collect();
    Ok(serde_json::json!({"daily":daily,"monthly":monthly,"timezone":"Asia/Bangkok"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn splits_bangkok_midnight_and_rolls_up_months_after_reopen() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("reports.db");
        let mut db = Ledger::open(&path, 8787).await?;
        let boundary = 31 * DAY - ICT;
        let rate = Total {
            gross: 86400,
            energy: 43200,
            fees: 864,
            watt_ms: 120,
            ..Total::default()
        };
        split_days(&mut db.pending, boundary - 250, boundary + 750, &rate)?;
        split_days(&mut db.pending, boundary + DAY, boundary + DAY + 250, &rate)?;
        db.save(&mut Planner::default(), None, boundary + DAY + 250)
            .await?;
        drop(db);
        let db = Ledger::open(&path, 8787).await?;
        let data = reports(&db.pool).await?;
        assert_eq!(data["daily"]["1970-01-31"]["gpu_ms"], 250);
        assert_eq!(data["daily"]["1970-02-01"]["gpu_ms"], 750);
        assert_eq!(data["monthly"]["1970-02"]["gpu_ms"], 1000);
        assert_eq!(data["monthly"]["1970-02"]["gross_thb"], 0.001);
        assert_eq!(data["monthly"]["1970-02"]["energy_thb"], 0.0005);
        Ok(())
    }
}
