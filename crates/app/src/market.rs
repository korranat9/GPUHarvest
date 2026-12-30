//! Public observations only. No credentials, orders, payouts or scheduling.
use crate::miner::{Algorithm, Benchmark};
use anyhow::{Context, Result, ensure};
use gpuharvest_core::economics::Profile;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PAYING: &str = "https://api2.nicehash.com/main/api/v2/public/simplemultialgo/info";
const BID: &str = "https://api.bitkub.com/api/v3/market/ticker?sym=BTC_THB";
const TTL: u64 = 300;
const FEMTO: u128 = 1_000_000_000_000_000;

#[derive(clap::Args)]
pub struct Options {
    /// Poll public NiceHash and Bitkub feeds in the background.
    #[arg(long)]
    market: bool,
    /// Show a normalized benchmark file on the local market page. Repeat for comparison.
    #[arg(long, requires = "market")]
    market_report: Vec<std::path::PathBuf>,
}

#[derive(Default)]
pub struct Feed {
    pub enabled: bool,
    pub reports: Vec<Benchmark>,
}

impl Options {
    pub fn load(self) -> Result<Feed> {
        ensure!(self.market_report.len() <= 16, "at most 16 benchmark files");
        let mut reports = Vec::new();
        for path in self.market_report {
            let file = std::fs::File::open(path)?;
            let meta = file.metadata()?;
            ensure!(meta.is_file() && meta.len() < 65536, "invalid report file");
            let benchmark: Benchmark = serde_json::from_reader(file)?;
            benchmark.validate(now())?;
            reports.push(benchmark);
        }
        ensure!(
            serde_json::to_vec(&reports)?.len() <= 8000,
            "reports exceed the dashboard size limit"
        );
        Ok(Feed {
            enabled: self.market,
            reports,
        })
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn client(secure: bool) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(secure)
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(6)))
        .user_agent("GPUHarvest/0.1")
        .build()
        .into()
}

pub(crate) fn get(agent: &ureq::Agent, url: &str) -> Result<(u64, Vec<u8>)> {
    let mut response = agent.get(url).call()?;
    ensure!(response.status() == 200, "expected an HTTP 200 response");
    let date = response
        .headers()
        .get("date")
        .context("missing provider date")?
        .to_str()?;
    let seconds = httpdate::parse_http_date(date)?
        .duration_since(UNIX_EPOCH)?
        .as_secs();
    let body = response
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_to_vec()?;
    Ok((seconds, body))
}

#[derive(Deserialize)]
struct Rates {
    #[serde(rename = "miningAlgorithms")]
    entries: Vec<Rate>,
}
#[derive(Deserialize)]
struct Rate {
    algorithm: String,
    paying: f64,
}

#[derive(Deserialize)]
struct Ticker {
    symbol: String,
    highest_bid: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Quote {
    pub nicehash_date_s: u64,
    pub bitkub_date_s: u64,
    pub expires_s: u64,
    pub btc_bid_satang: u64,
    pub femto_btc_per_gh_day: BTreeMap<Algorithm, u64>,
}

pub fn fetch() -> Result<Quote> {
    let agent = client(true);
    let (pay_date, rates) = get(&agent, PAYING).context("NiceHash public rates unavailable")?;
    let (bid_date, ticker) = get(&agent, BID).context("Bitkub public bid unavailable")?;
    parse(&rates, pay_date, &ticker, bid_date, now())
}

/// One producer per process. HTTP requests only read the latest observation.
pub fn feed() -> tokio::sync::watch::Receiver<Option<Quote>> {
    let (tx, rx) = tokio::sync::watch::channel(None);
    std::thread::spawn(move || {
        while !tx.is_closed() {
            let value = fetch()
                .map_err(|e| eprintln!("Market refresh failed: {e}"))
                .ok();
            if tx.send(value).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_secs(120));
        }
    });
    rx
}

fn satang(text: &str) -> Result<u64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    ensure!(
        !whole.is_empty()
            && whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit()),
        "invalid bid"
    );
    let cents: u64 = format!("{fraction:0<2}")[..2].parse()?;
    let value = whole
        .parse::<u64>()?
        .checked_mul(100)
        .and_then(|v| v.checked_add(cents))
        .context("bid overflow")?;
    ensure!(
        value > 0 && value <= 100_000_000_000,
        "bid outside supported range"
    );
    Ok(value)
}

fn parse(rates: &[u8], pay_date: u64, ticker: &[u8], bid_date: u64, at: u64) -> Result<Quote> {
    let rows: Vec<Ticker> = serde_json::from_slice(ticker)?;
    ensure!(
        rows.len() == 1 && rows[0].symbol == "BTC_THB",
        "missing or ambiguous BTC_THB"
    );
    let mut values = BTreeMap::new();
    for rate in serde_json::from_slice::<Rates>(rates)?.entries {
        let Some(algo) = Algorithm::parse(&rate.algorithm) else {
            continue;
        };
        ensure!(
            rate.paying.is_finite() && (0.0..=1000.0).contains(&rate.paying),
            "invalid paying rate"
        );
        // Quantize the provider's floating-point value once at the data boundary.
        let amount = (rate.paying * FEMTO as f64).floor() as u64;
        ensure!(
            values.insert(algo, amount).is_none(),
            "duplicate paying rate"
        );
    }
    ensure!(!values.is_empty(), "no supported NiceHash rates");
    let quote = Quote {
        nicehash_date_s: pay_date,
        bitkub_date_s: bid_date,
        expires_s: pay_date.min(bid_date).saturating_add(TTL),
        btc_bid_satang: satang(&rows[0].highest_bid)?,
        femto_btc_per_gh_day: values,
    };
    ensure!(quote.fresh(at), "stale or future market response");
    Ok(quote)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub benchmarks: Vec<Benchmark>,
    pub tariff_milli_thb_kwh: u32,
    pub fee_bps: u16,
}

impl Comparison {
    pub fn evaluate(self, quote: &Quote, at: u64) -> Result<Vec<Vec<Projection>>> {
        ensure!(
            (1..=16).contains(&self.benchmarks.len()),
            "expected 1 to 16 reports"
        );
        self.benchmarks
            .into_iter()
            .map(|benchmark| {
                quote.project(
                    &Inputs {
                        benchmark,
                        tariff_milli_thb_kwh: self.tariff_milli_thb_kwh,
                        fee_bps: self.fee_bps,
                    },
                    at,
                )
            })
            .collect()
    }
}

pub struct Inputs {
    pub benchmark: Benchmark,
    pub tariff_milli_thb_kwh: u32,
    pub fee_bps: u16,
}

#[derive(Serialize)]
pub struct Projection {
    pub device: u32,
    algorithm: Algorithm,
    gross_milli_thb_day: u32,
    #[serde(skip)]
    pub profile: Profile,
    estimate: gpuharvest_core::economics::Estimate,
}

impl Quote {
    pub fn fresh(&self, at: u64) -> bool {
        self.expires_s
            == self
                .nicehash_date_s
                .min(self.bitkub_date_s)
                .saturating_add(TTL)
            && (1..=100_000_000_000).contains(&self.btc_bid_satang)
            && at < self.expires_s
            && self.nicehash_date_s.max(self.bitkub_date_s) <= at.saturating_add(30)
    }

    pub fn project(&self, input: &Inputs, at: u64) -> Result<Vec<Projection>> {
        ensure!(self.fresh(at), "market data expired");
        input.benchmark.validate(at)?;
        ensure!(
            input.fee_bps <= 10000 && input.tariff_milli_thb_kwh <= 1_000_000,
            "invalid fee or tariff"
        );
        self.price_reference(input)
    }

    // Historical replay uses the measured throughput as a fixed scenario input.
    pub(crate) fn price_reference(&self, input: &Inputs) -> Result<Vec<Projection>> {
        let algorithm = input.benchmark.algorithm;
        let rate = *self
            .femto_btc_per_gh_day
            .get(&algorithm)
            .context("algorithm unavailable")?;
        input
            .benchmark
            .devices
            .iter()
            .map(|row| {
                // H/s to GH/s, femto-BTC to BTC, satang to milli-THB. Floor gross once.
                let gross = u128::from(rate)
                    .checked_mul(row.mean_hs.into())
                    .and_then(|n| n.checked_mul(self.btc_bid_satang.into()))
                    .and_then(|n| n.checked_mul(10))
                    .context("gross overflow")?
                    / (FEMTO * 1_000_000_000);
                let profile = Profile {
                    name: format!("{algorithm:?}"),
                    gross_milli_thb_day: gross.try_into()?,
                    fee_bps: input.fee_bps,
                    incremental_w: row.mean_w,
                    switch_milli_thb: 0,
                };
                Ok(Projection {
                    device: row.device,
                    algorithm,
                    gross_milli_thb_day: profile.gross_milli_thb_day,
                    estimate: profile.estimate(input.tariff_milli_thb_kwh, false),
                    profile,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const RATES: &[u8] = br#"{"miningAlgorithms":[{"algorithm":"ETCHASH","paying":0.00001},{"algorithm":"KAWPOW","paying":0.00002}]}"#;
    const TICKER: &[u8] = br#"[{"symbol":"BTC_THB","highest_bid":"2000000.009"}]"#;

    #[test]
    fn older_response_controls_expiry_and_future_dates_fail() -> Result<()> {
        let q = parse(RATES, 100, TICKER, 120, 120)?;
        assert_eq!(q.btc_bid_satang, 200_000_000);
        assert_eq!(q.femto_btc_per_gh_day[&Algorithm::Etchash], 10_000_000_000);
        assert!(q.fresh(399) && !q.fresh(400));
        assert!(parse(RATES, 100, TICKER, 120, 400).is_err());
        assert!(parse(RATES, 151, TICKER, 120, 120).is_err());
        Ok(())
    }

    #[test]
    fn invalid_or_ambiguous_quotes_are_unusable() {
        for price in ["0", "-3", "NaN", "1e10", "1..2", "99999999999999999999"] {
            assert!(satang(price).is_err());
        }
        assert!(parse(RATES, 1, b"[]", 1, 1).is_err());
        let dup = br#"{"miningAlgorithms":[{"algorithm":"ETCHASH","paying":1},{"algorithm":"ETCHASH","paying":1}]}"#;
        assert!(parse(dup, 1, TICKER, 1, 1).is_err());
    }

    #[test]
    fn prices_hashrate_once_and_rounds_costs_conservatively() -> Result<()> {
        let benchmark =
            crate::miner::replay(include_bytes!("../../../examples/rigel-etchash.json"))?;
        let instant = benchmark.measured_s;
        let mut quote = parse(RATES, instant, TICKER, instant, instant)?;
        let mut inputs = Inputs {
            benchmark,
            fee_bps: 101,
            tariff_milli_thb_kwh: 4300,
        };
        // 0.027 GH/s * 0.00001 BTC/GH/day * 2,000,000 THB/BTC
        let projection = quote.project(&inputs, instant)?;
        assert_eq!(projection[0].gross_milli_thb_day, 540);
        assert_eq!(projection[0].estimate.fees_milli_thb, 6);
        assert_eq!(projection[0].estimate.energy_milli_thb, 9392);
        assert_eq!(projection[0].estimate.net_milli_thb, -8858);
        inputs.fee_bps = 10001;
        assert!(quote.project(&inputs, instant).is_err());
        inputs.fee_bps = 0;
        assert!(quote.project(&inputs, instant + 300).is_err());
        quote.femto_btc_per_gh_day.clear();
        assert!(quote.project(&inputs, instant).is_err());
        Ok(())
    }
}
