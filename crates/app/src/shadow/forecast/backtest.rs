//! Point-in-time price replay. Unknown minutes never count as idle observations.
use super::*;
use sqlx::SqlitePool;
const DAY: u64 = 86_400_000;

pub(crate) struct Archive {
    pool: SqlitePool,
    last: Option<(u64, u64)>,
    reference: Option<String>,
}

impl Archive {
    pub async fn open(pool: SqlitePool) -> Result<Self> {
        sqlx::query("CREATE TABLE IF NOT EXISTS market_history (observed INTEGER PRIMARY KEY, body TEXT NOT NULL)").execute(&pool).await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS market_reference (id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL)").execute(&pool).await?;
        let latest: Option<String> =
            sqlx::query_scalar("SELECT body FROM market_history ORDER BY observed DESC LIMIT 1")
                .fetch_optional(&pool)
                .await?;
        let last = latest
            .as_deref()
            .map(serde_json::from_str::<Quote>)
            .transpose()?
            .map(|q| (q.nicehash_date_s, q.bitkub_date_s));
        Ok(Self {
            pool,
            last,
            reference: None,
        })
    }

    pub async fn record(&mut self, now: u64, q: &Quote, frame: Option<&Frame>) -> Result<()> {
        let key = (q.nicehash_date_s, q.bitkub_date_s);
        if !q.fresh(now / 1000) || self.last == Some(key) {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT OR IGNORE INTO market_history VALUES(?,?)")
            .bind(i64::try_from(now)?)
            .bind(serde_json::to_string(q)?)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM market_history WHERE observed < ?")
            .bind(now.saturating_sub(31 * DAY) as i64)
            .execute(&mut *tx)
            .await?;
        if let Some(f) = frame
            && (1..=16).contains(&f.reports.len())
            && f.reports.iter().all(|b| {
                !matches!(b.source, Source::Fixture)
                    && b.measured_s <= now / 1000
                    && b.validate(b.measured_s).is_ok()
            })
        {
            let body = serde_json::to_string(&f.reports)?;
            if self.reference.as_ref() != Some(&body) {
                sqlx::query("INSERT OR REPLACE INTO market_reference VALUES(1,?)")
                    .bind(&body)
                    .execute(&mut *tx)
                    .await?;
                self.reference = Some(body);
            }
        }
        tx.commit().await?;
        self.last = Some(key);
        Ok(())
    }

    pub async fn devices(pool: &SqlitePool) -> Result<BTreeSet<u32>> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT body FROM market_reference WHERE id=1")
                .fetch_optional(pool)
                .await?;
        let reports: Vec<Benchmark> = serde_json::from_str(raw.as_deref().unwrap_or("[]"))?;
        Ok(reports
            .iter()
            .flat_map(|b| b.devices.iter().map(|d| d.device))
            .collect())
    }

    pub async fn compare(
        pool: SqlitePool,
        baseline: Settings,
        draft: Settings,
        fee: u16,
    ) -> Result<Json<Value>, StatusCode> {
        if !draft.valid() {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        let end = clock() / 60000 * 60000;
        let fail = StatusCode::SERVICE_UNAVAILABLE;
        let reports: String = sqlx::query_scalar("SELECT body FROM market_reference WHERE id=1")
            .fetch_one(&pool)
            .await
            .map_err(|_| fail)?;
        let rows = sqlx::query_as::<_, (i64,String)>(
            "SELECT observed,body FROM market_history WHERE observed>=? AND observed<=? ORDER BY observed",
        )
        .bind((end-30*DAY-300000) as i64)
        .bind(clock() as i64)
        .fetch_all(&pool).await.map_err(|_|fail)?;
        tokio::task::spawn_blocking(move || build(end, rows, &reports, &baseline, &draft, fee))
            .await
            .map_err(|_| fail)?
            .map(Json)
            .map_err(|_| fail)
    }
}

fn build(
    end: u64,
    rows: Vec<(i64, String)>,
    reports: &str,
    baseline: &Settings,
    draft: &Settings,
    fee: u16,
) -> Result<Value> {
    let reports: Vec<Benchmark> = serde_json::from_str(reports)?;
    ensure!((1..=16).contains(&reports.len()), "missing reference");
    let mut seen = BTreeSet::new();
    for b in &reports {
        b.validate(b.measured_s)?;
        ensure!(
            !matches!(b.source, Source::Fixture)
                && b.devices
                    .iter()
                    .all(|r| seen.insert((r.device, b.algorithm))),
            "invalid reference"
        );
    }
    let measured = reports.iter().map(|b| b.measured_s).min();
    let inputs: Vec<_> = reports
        .into_iter()
        .map(|benchmark| Inputs {
            benchmark,
            fee_bps: fee,
            tariff_milli_thb_kwh: 0,
        })
        .collect();
    let mut prices = BTreeMap::new();
    let mut samples = Vec::new();
    for (t, body) in rows {
        let q: Quote = serde_json::from_str(&body)?;
        let t = u64::try_from(t)?;
        if q.fresh(t / 1000) {
            prices.insert(t, q);
        }
    }
    let mut buckets = BTreeMap::new();
    for (&t, q) in &prices {
        let day = (t + 25200000) / DAY;
        let bid = q.btc_bid_satang;
        let entry = buckets.entry(day).or_insert((bid, bid, bid, 0, q));
        entry.0 = entry.0.min(bid);
        entry.1 = entry.1.max(bid);
        entry.2 = bid;
        entry.3 += 1;
        entry.4 = q;
    }
    for (day, (low, high, last, count, q)) in buckets {
        samples.push(json!({"date_ms":day*DAY,"low":low,"high":high,"last":last,"count":count,"rates":q.femto_btc_per_gh_day}));
    }
    let mut results = Vec::new();
    for days in [7u32, 30] {
        let start = end - u64::from(days) * DAY;
        let mut totals = [Amount::default(), Amount::default()];
        let mut running = [BTreeMap::new(), BTreeMap::new()];
        let mut covered = 0;
        let mut daily = Vec::new();
        let mut prev = [0, 0];
        let mut count = 0;
        for minute in 0..days * 1440 {
            let at = start + u64::from(minute) * 60000;
            let mut cards = BTreeMap::<u32, Vec<Profile>>::new();
            if let Some((_, q)) = prices.range(..=at).next_back()
                && q.expires_s.saturating_mul(1000) >= at + 60000
                && inputs
                    .iter()
                    .all(|i| q.femto_btc_per_gh_day.contains_key(&i.benchmark.algorithm))
            {
                for input in &inputs {
                    for p in q.price_reference(input)? {
                        cards.entry(p.device).or_default().push(p.profile);
                    }
                }
            }
            if cards.is_empty() {
                for r in &mut running {
                    r.clear();
                }
            } else {
                let cards: Vec<_> = cards
                    .into_iter()
                    .map(|(id, p)| (id, Health::Ready, p))
                    .collect();
                covered += 1;
                count += 1;
                for (i, s) in [baseline, draft].into_iter().enumerate() {
                    step(&cards, s, at, minute, true, &mut running[i], &mut totals[i])?;
                }
            }
            if minute % 1440 == 1439 {
                let net = [totals[0].net(), totals[1].net()];
                daily.push(json!({"end":at+60000,"minutes":count,"current":(net[0]-prev[0]) as f64/1440000.0,"draft":(net[1]-prev[1]) as f64/1440000.0}));
                prev = net;
                count = 0;
            }
        }
        results.push(json!({"days":days,"covered":covered,"current":totals[0].report(),"draft":totals[1].report(),"daily":daily}));
    }
    Ok(
        json!({"end":end,"measured_s":measured,"fee_bps":fee,"prices":samples,"windows":results,"latest":prices.last_key_value().map(|(at,q)|json!({"at":at,"quote":q}))}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reference() -> String {
        serde_json::json!([{"source":"lolminer_offline","version":"test","algorithm":"ETCHASH","measured_s":86400,"warmup_s":12,"duration_s":11,"samples":5,"devices":[{"device":0,"mean_hs":1000000000,"min_hs":1000000000,"max_hs":1000000000,"mean_w":100,"peak_c":54,"shares":null}]}]).to_string()
    }
    fn quote(t: u64) -> Quote {
        let seconds = t / 1000;
        Quote {
            nicehash_date_s: seconds,
            bitkub_date_s: seconds,
            expires_s: seconds + 300,
            btc_bid_satang: 100000000,
            femto_btc_per_gh_day: BTreeMap::from([(
                crate::miner::Algorithm::Etchash,
                24_000_000_000,
            )]),
        }
    }
    #[test]
    fn replay_uses_only_fully_covered_minutes_and_distinct_windows() -> Result<()> {
        let end = 40 * DAY;
        let rows = [end - 10 * DAY, end - 6 * 60000 + 1, end - 30000]
            .into_iter()
            .map(|t| (t as i64, serde_json::to_string(&quote(t)).unwrap()))
            .collect();
        let baseline = Settings::default();
        let mut draft = baseline.clone();
        draft.flat = 100000;
        let r = build(end, rows, &reference(), &baseline, &draft, 0)?;
        for (i, n) in [4, 9].into_iter().enumerate() {
            let w = &r["windows"][i];
            assert_eq!(w["covered"], n);
            assert_eq!(w["current"]["gpu_minutes"], n);
            assert_eq!(w["draft"]["gpu_minutes"], 0);
            assert!(
                (w["current"]["net"].as_f64().unwrap() - f64::from(n) * 13.68 / 1440.0).abs()
                    < 1e-10
            );
        }
        Ok(())
    }
    #[tokio::test]
    async fn repeated_quotes_deduplicate_and_old_prices_expire() -> Result<()> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        let mut a = Archive::open(pool.clone()).await?;
        let q = quote(DAY);
        a.record(DAY, &q, None).await?;
        let mut a = Archive::open(pool.clone()).await?;
        a.record(DAY + 1000, &q, None).await?;
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM market_history")
            .fetch_one(&pool)
            .await?;
        assert_eq!(count, 1);
        let later = 40 * DAY;
        a.record(later, &quote(later), None).await?;
        let rows: Vec<i64> = sqlx::query_scalar("SELECT observed FROM market_history")
            .fetch_all(&pool)
            .await?;
        assert_eq!(rows, vec![later as i64]);
        Ok(())
    }

    #[test]
    fn complete_month_uses_changing_prices_and_exact_rolling_cutoffs() -> Result<()> {
        let end = 40 * DAY;
        let mut rows = Vec::new();
        for t in (end - 30 * DAY..end).step_by(300000) {
            let mut q = quote(t);
            if t < end - 7 * DAY {
                q.btc_bid_satang /= 2;
            }
            rows.push((t as i64, serde_json::to_string(&q)?));
        }
        let baseline = Settings::default();
        let mut draft = baseline.clone();
        draft.flat = 0;
        let data = build(end, rows, &reference(), &baseline, &draft, 0)?;
        for (i, days) in [7, 30].into_iter().enumerate() {
            let w = &data["windows"][i];
            assert_eq!(w["covered"], days * 1440);
            assert_eq!(w["draft"]["net"], 168.0 + f64::from(days - 7) * 12.0);
            let net = w["daily"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d["current"].as_f64().unwrap())
                .sum::<f64>();
            assert!((net - w["current"]["net"].as_f64().unwrap()).abs() < 1e-8);
        }
        Ok(())
    }
}
