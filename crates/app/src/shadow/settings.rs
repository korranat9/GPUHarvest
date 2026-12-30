//! Weekly Bangkok-time rules for simulated assignments only.
use super::*;
use sqlx::SqlitePool;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    enabled: bool,
    days: [bool; 7],
    start: u16,
    end: u16,
}
impl Window {
    fn valid(&self) -> bool {
        self.start < 1440 && self.end < 1440 && (!self.enabled || self.days.contains(&true))
    }

    fn includes(&self, ms: u64) -> bool {
        let local = ms / 60_000 + 420;
        // 1970-01-01 was Thursday. Overnight windows belong to their start day.
        let day = ((local / 1440 + 3) % 7) as usize;
        let minute = (local % 1440) as u16;
        if self.start < self.end {
            self.days[day] && (self.start..self.end).contains(&minute)
        } else {
            (self.days[day] && minute >= self.start)
                || (self.days[(day + 6) % 7] && minute < self.end)
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DevicePolicy {
    enabled: bool,
    max_w: u16,
    minimum_net: u32,
    off_peak_only: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    pub flat: u32,
    peak_price: u32,
    peak: Window,
    schedule: Window,
    devices: BTreeMap<u32, DevicePolicy>,
}
impl Default for Settings {
    fn default() -> Self {
        let schedule = Window {
            days: [true; 7],
            ..Window::default()
        };
        let peak = Window {
            days: [true, true, true, true, true, false, false],
            start: 540,
            end: 1320,
            enabled: false,
        };
        Self {
            flat: 4300,
            peak_price: 4300,
            peak,
            schedule,
            devices: BTreeMap::new(),
        }
    }
}
impl Settings {
    pub(super) fn valid(&self) -> bool {
        self.flat <= 1_000_000
            && self.peak_price <= 1_000_000
            && self.peak.valid()
            && self.schedule.valid()
            && self.devices.len() <= 64
            && self
                .devices
                .values()
                .all(|p| p.max_w <= 3000 && p.minimum_net <= 1_000_000_000)
    }
    pub fn is_peak(&self, ms: u64) -> bool {
        self.peak.enabled && self.peak.includes(ms)
    }
    pub fn price(&self, ms: u64) -> u32 {
        if self.is_peak(ms) {
            self.peak_price
        } else {
            self.flat
        }
    }

    pub fn restrict(
        &self,
        id: u32,
        ms: u64,
        price: u32,
        choices: &mut Vec<Profile>,
    ) -> Option<&'static str> {
        if self.schedule.enabled && !self.schedule.includes(ms) {
            return Some("Outside schedule");
        }
        let rule = self.devices.get(&id)?;
        if !rule.enabled {
            return Some("GPU disabled");
        }
        if rule.off_peak_only && self.is_peak(ms) {
            return Some("Peak hours");
        }
        if !choices.is_empty() {
            choices.retain(|p| {
                (rule.max_w == 0 || p.incremental_w <= rule.max_w)
                    && (rule.minimum_net == 0
                        || p.estimate(price, false).net_milli_thb >= i64::from(rule.minimum_net))
            });
            if choices.is_empty() {
                return Some("Outside GPU limits");
            }
        }
        None
    }

    pub async fn load(pool: &SqlitePool, flat: u32) -> Result<Self> {
        sqlx::query("CREATE TABLE IF NOT EXISTS shadow_settings (id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL)").execute(pool).await?;
        let raw: Option<String> = sqlx::query_scalar("SELECT body FROM shadow_settings WHERE id=1")
            .fetch_optional(pool)
            .await?;
        let mut rules: Self = raw
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default();
        rules.flat = flat;
        ensure!(rules.valid(), "invalid scheduler settings");
        Ok(rules)
    }

    pub async fn save(&self, pool: &SqlitePool) -> Result<(), StatusCode> {
        if !self.valid() {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        let error = StatusCode::INTERNAL_SERVER_ERROR;
        let mut tx = pool.begin().await.map_err(|_| error)?;
        sqlx::query("INSERT OR REPLACE INTO shadow_tariff VALUES(1,?)")
            .bind(i64::from(self.flat))
            .execute(&mut *tx)
            .await
            .map_err(|_| error)?;
        sqlx::query("INSERT OR REPLACE INTO shadow_settings VALUES(1,?)")
            .bind(serde_json::to_string(self).map_err(|_| error)?)
            .execute(&mut *tx)
            .await
            .map_err(|_| error)?;
        tx.commit().await.map_err(|_| error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MON: u64 = (4 * 24 - 7) * 3_600_000;
    const H: u64 = 3_600_000;
    #[test]
    fn windows_use_local_start_day_and_exclusive_end() {
        let mut w = Window {
            enabled: true,
            days: [true, false, false, false, false, false, false],
            start: 1320,
            end: 360,
        };
        assert!(!w.includes(MON + 21 * H));
        assert!(w.includes(MON + 22 * H));
        assert!(w.includes(MON + 29 * H));
        assert!(!w.includes(MON + 30 * H));
        assert!(!w.includes(MON + 46 * H));
        w.end = w.start;
        assert!(w.includes(MON + 45 * H));
        assert!(!w.includes(MON + 46 * H));
        w.days = [false; 7];
        assert!(!w.valid());
    }
    #[tokio::test]
    async fn peak_price_and_device_limits_persist() -> Result<()> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        sqlx::query("CREATE TABLE shadow_tariff(id INTEGER PRIMARY KEY,price INTEGER)")
            .execute(&pool)
            .await?;
        let mut s = Settings::load(&pool, 3000).await?;
        s.peak.enabled = true;
        s.peak_price = 6000;
        s.devices.insert(
            0,
            DevicePolicy {
                enabled: true,
                max_w: 110,
                minimum_net: 1000,
                off_peak_only: true,
            },
        );
        assert!(s.save(&pool).await.is_ok());
        let s = Settings::load(&pool, 3000).await?;
        assert_eq!(s.price(MON + 9 * H), 6000);
        assert_eq!(s.price(MON + 22 * H), 3000);
        assert_eq!(s.price(MON + 5 * 24 * H + 12 * H), 3000);
        let mut jobs = vec![];
        assert_eq!(
            s.restrict(0, MON + 10 * H, 6000, &mut jobs),
            Some("Peak hours")
        );
        assert_eq!(s.restrict(1, MON + 10 * H, 6000, &mut jobs), None);
        for (power, gross) in [(111, 20000), (100, 8000), (100, 8200)] {
            jobs.push(Profile {
                name: gross.to_string(),
                gross_milli_thb_day: gross,
                fee_bps: 0,
                incremental_w: power,
                switch_milli_thb: 0,
            });
        }
        assert_eq!(s.restrict(0, MON, 3000, &mut jobs), None);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].gross_milli_thb_day, 8200);
        Ok(())
    }
}
