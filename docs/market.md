# Measure hashpower and compare public rates

GPUHarvest can read a local Rigel API, replay synthetic samples or run a tightly bounded [offline lolMiner benchmark](#offline-lolminer-benchmark). The market page combines reports with public hashpower rates and a BTC/THB bid. No account, wallet or pool is required. The software never places an order or starts work based on a quote.

## Try the market page

```sh
cargo run --locked -- serve --market
```

Open [Market](http://127.0.0.1:8787/market) and select **Try example**. This combines simulated KAWPOW speeds with public quotes. Set the tariff and total applicable fees. The initial 4.30 THB/kWh and zero fees are illustrative. The inputs stay local. **Mining lab** and **Dry run** remain fully synthetic.

On Linux, use `monitor --market` to see the same page alongside hardware telemetry. Either server can preload local benchmark JSON using a repeated `--market-report path.json` flag. Only explicitly supplied reports appear under **Local reports**. Use the file picker to compare other reports. All reports in one comparison use the same quote pair. The dashboard accepts up to 16 reports with an 8 KB combined request limit.

## Read a local miner

The experimental Rigel adapter queries `GET /stat` on IPv4 loopback. Configure a trusted miner to bind its API only to loopback, for example with [Rigel's API binding option](https://github.com/rigelminer/rigel). Use the port you own. The adapter has no start, stop or configuration access to Rigel.

```sh
gpuharvest miner-stats --port 5000
gpuharvest benchmark --port 5000 --warmup-s 30 --samples 31 > rigel.json
```

The default window takes 31 readings at least two seconds apart after warmup. Use one algorithm per miner. Selected devices must report active mining, a unique PCI mapping, speed in H/s, board power, core temperature and share counters. A gap over ten seconds, counter reset, mapping change, thermal guard or unsupported algorithm invalidates the window. The collector stops reading on failure. It cannot stop an independently operated miner.

The parser was checked against a [public example of the Rigel 1.12.2 schema](https://github.com/RainbowMiner/RainbowMiner/issues/2616#issuecomment-1884917507) and tested with synthetic loopback responses. Other revisions may differ. Live Rigel compatibility remains unverified. Raw miner API output can contain pool credentials. Never publish it.

Replay both synthetic recordings without running any miner.

```sh
gpuharvest benchmark --replay examples/rigel-kawpow.json > kawpow.json
gpuharvest benchmark --replay examples/rigel-etchash.json > etchash.json
gpuharvest serve --market --market-report kawpow.json --market-report etchash.json
```

## Offline lolMiner benchmark

This opt-in feature targets Linux x86-64 with NVML, NVIDIA CUDA devices, Bubblewrap at `/usr/bin/bwrap` and working unprivileged namespaces. Use a dedicated machine whenever possible. The command can consume most of the selected GPU's memory and power. Do not disable system restrictions to make the sandbox work.

Obtain [lolMiner 1.98a for Linux](https://github.com/Lolliedieb/lolMiner-releases/releases/tag/1.98a) yourself, review its license and verify the archive against the [release metadata](https://api.github.com/repos/Lolliedieb/lolMiner-releases/releases/tags/1.98a). This external binary is proprietary. GPUHarvest neither downloads it nor bundles it. The following commands assume the original archive is already in the working directory. Keep the executable outside the checkout.

```sh
echo '0b8078299654a12846e4967f1db3506409cfb8b1031687a910965d1a99c6f270  lolMiner_v1.98a_Lin64.tar.gz' | sha256sum -c -
```

Continue only on a match. The command also verifies the executable digest before every run.

```sh
work=$(mktemp -d)
tar -xOf lolMiner_v1.98a_Lin64.tar.gz 1.98a/lolMiner > "$work/lolMiner"
chmod 500 "$work/lolMiner"
cargo build --locked --features miner-bench
bin=target/debug/gpuharvest
"$bin" miner-bench --binary "$work/lolMiner" --gpu 0 --algorithm ETCHASH
```

The last command checks the digest, GPU and installed Bubblewrap path. Only the following explicit invocations run diagnostics. Each uses one physical GPU and a private network namespace. A default run lasts about 23 seconds plus checks. Wait for complete release before changing GPU.

```sh
"$bin" miner-bench --binary "$work/lolMiner" --gpu 0 --algorithm ETCHASH --execute > "$work/etc.json"
"$bin" miner-bench --binary "$work/lolMiner" --gpu 0 --algorithm AUTOLYKOS2 --execute > "$work/ergo.json"
"$bin" monitor --market --market-report "$work/etc.json" --market-report "$work/ergo.json"
```

- Use the NVML index from `setup`. GPU selection uses the UUID and the matching device node. Index labels in saved reports describe placement at measurement time. Remeasure after driver, hardware, tuning or configuration changes.
- Resident contexts block execution unless the operator explicitly supplies `--allow-resident`. Sharing can impact latency and VRAM. The preflight requires low utilization, idle video engines, temperatures below 60 °C and at least 8,192 MiB free for ETCHASH or 15,000 MiB for AUTOLYKOS2.
- Stop new and active diagnostics with `cuda-control pause`. This marker is shared with CUDA trials under the same user and state directory. Use `cuda-control resume` after exit. Resume starts nothing.
- A temperature of 72 °C, free memory at or below 2,048 MiB, an unexpected process, stale telemetry or a power-limit change interrupts the run. Verify the host manually if the command reports an unconfirmed release. See [the containment decision](adr/0006-miner-bench.md).
- Epoch 440 is fixed for reproducibility. The parser skips six initial two-second speed reports and requires at least three subsequent positive readings. Power is the rounded-up mean board draw after the 12-second warmup. Peak temperature refers to that same measurement window. Short windows, sensor averaging and repeated speed reports limit confidence. No shares are submitted in offline mode.

## Price a measurement

```sh
gpuharvest market
gpuharvest market --benchmark rigel.json --tariff-milli-thb-kwh 4300 --fee-bps 100
```

The second command models a combined 1% fee. Include only costs that are not already reflected in the quoted rate or measured speed. Pool shares are diagnostic counters and do not prove settlement.

| Data | Source and use |
| --- | --- |
| Hashpower | [NiceHash public rates](https://api2.nicehash.com/main/api/v2/public/simplemultialgo/info), paired by algorithm using the [NiceHash Miner conversion](https://github.com/nicehash/NiceHashMiner/blob/master/src/NHMCore/Mining/AlgorithmContainer.cs). Rates are BTC per GH/s per day. |
| BTC/THB | [Bitkub v3 ticker](https://github.com/bitkub/bitkub-official-api-docs/blob/master/rest-v3.md#get-apiv3marketticker), highest bid rounded down to satang. |
| Device speed and power | Declared benchmark source, version and device index. ETHASH and ETCHASH are distinct. AUTOLYKOS2 maps to AUTOLYKOS. Other supported rates are KAWPOW and OCTOPUS. |

The CLI fetches once. With `--market`, one server thread polls every 120 seconds. Browser requests only read that cache. A failed refresh clears the quote. Provider HTTP dates are observation proxies, not trade timestamps. The older response expires after five minutes. Future dates beyond 30 seconds and reports at least 24 hours old are rejected.

Paying rates are quantized to femto-BTC. Gross THB equals the rate in BTC multiplied by H/s divided by one billion, then multiplied by the BTC/THB bid. Daily board electricity is watts times 24 divided by 1,000, multiplied by the tariff. Gross rounds down and expenses round up to milli-THB. The break-even tariff uses gross less entered fees. This model excludes power outside the GPU, startup, slippage, downtime, rejected work, payout thresholds and taxes. It estimates a hashpower sale over 24 hours at unchanged rates. It cannot establish pool revenue or actual earnings.

## Shadow scheduler

Use two terminals to see what the scheduler would choose. Start a Linux monitor with real, recent [benchmark reports](#offline-lolminer-benchmark) for the same GPU indices. Supply at most one report per device and algorithm. Confirm index mappings after any configuration change. Reports lack stable hardware identities.

```sh
gpuharvest monitor --market --market-report etc.json --market-report ergo.json
```

Run the scheduler on the same host or use a [local SSH forward](monitoring.md) to the trusted monitor. Keep clocks synchronized. Substitute the forwarded port and your own costs. The defaults below represent 4.30 THB/kWh and 0% fees.

```sh
gpuharvest shadow --monitor-port 8787 --port 8788 --tariff-milli-thb-kwh 4300 --fee-bps 0
```

Open [GPU assignments](http://127.0.0.1:8788). The worker runs with the browser closed. Stop it with Ctrl+C. The [shadow ledger](#history-and-recovery) persists across restarts. The Market page's form only affects that page. Open [Settings](#schedules-and-device-policies) to change pricing and eligibility.

- Every half second the worker reads the monitor's cached reports, quotes and telemetry over loopback. It never starts a miner, sends commands, reserves hardware or changes another process. A release ends a simulated assignment.
- Only a ready card with zero processes can take the highest positive estimated daily margin. A resident graphics or compute context protects the card even at zero utilization. A missing profile leaves that device idle.
- A profitable incumbent switches after at least ten minutes when the gain exceeds both 1 THB/day and 5%. A loss or zero margin bypasses those limits. The projection assumes zero switching cost.
- At the first observed owner activity, unsafe temperature or unknown health, that GPU yields immediately. Other eligible GPUs continue. The next ready observation triggers a fresh choice. Sampling can miss activity between readings.
- A failed input, skipped telemetry sequence, sample age of three seconds, expired quote, invalid report, duplicate mapping or fixture releases all assignments. Recovery requires fresh valid inputs. Reports expire after 24 hours. Load new measurements into the monitor to continue.

Read the latest decisions and transitions locally with the following command. A null view means the scheduler has suspended assignments. HTTP 503 means no fresh snapshot is available.

```sh
curl -fsS -H 'X-GPUHarvest: shadow' http://127.0.0.1:8788/api/v1/shadow
```

## History and recovery

The shadow worker creates `shadow.db` in the working directory by default. Choose an explicit local path with `--ledger` for predictable restarts. This file is separate from the scenario simulator's `--db`. Use one private local file per monitor and stable device mapping. The ledger checks the monitor port, which cannot identify a machine behind an SSH tunnel. Start a new ledger after changing hardware or redirecting the tunnel.

```sh
gpuharvest shadow --monitor-port 8787 --ledger workstation.db --tariff-milli-thb-kwh 4300 --fee-bps 0
```

Repeat the command after a restart. Omit the tariff argument to reuse the dashboard setting. Supply fees on each launch. Past totals retain their original rates. A single writer holds the adjacent lock file. Keep that file in place and use SQLite's backup facility for a live backup.

- **Accumulated estimates** shows gross revenue, fees, electricity, net THB, GPU-hours and kWh. Expand a device with recorded runtime for its breakdown. Two assigned cards running for an hour contribute two GPU-hours. Protected and idle cards add nothing.
- **Assignment history** shows the latest 32 starts, switches and releases with local timestamps and reasons. Select **Browse history** for older pages. Entries remain in SQLite until you remove the ledger. Earlier in-memory sessions cannot be imported.
- Each validated interval uses the preceding assignment's estimated daily rates multiplied by elapsed milliseconds divided by 86,400,000. The worker accumulates integer rate-time products before converting to THB. Energy uses benchmark watts multiplied by elapsed milliseconds divided by 3,600,000,000 for kWh. These are simulated board-level estimates, excluding the rest of the machine.
- Repeated samples do not add another interval. The worker drops intervals across missing inputs, sampling gaps, expired observations and restarts. At most the uncommitted interval is lost on a crash. An SQLite transaction commits the checkpoint and transitions together before publishing a decision. A failed commit stops scheduling and makes the live endpoint unavailable.
- Recovery restores totals, history and previous assignments with elapsed dwell time. The first new observation must pass the normal market, benchmark and device checks before an assignment can continue. Existing work takes priority. The worker never replays hardware commands or charges for downtime.

The live response includes `ledger.total`, `ledger.devices`, `ledger.saved_ms` and `ledger.restored_ms`. The latter is null for a new ledger. Fetch history as newest-first pairs of ID and transition. Append `?before=ID` using the last returned ID to read the next page.

```sh
curl -fsS -H 'X-GPUHarvest: shadow' http://127.0.0.1:8788/api/v1/shadow/history
```

## Period reports and alerts

On **GPU assignments**, choose **Daily** or **Monthly**. The chart shows gross simulated THB for the latest 14 active days or 12 active months. Expand a period for fees, electricity, net, energy and runtime. **Download CSV** exports all recorded periods at the selected granularity. The dashboard refreshes these reports every ten seconds.

Reporting uses Bangkok time (UTC+7). Intervals crossing midnight are split at the boundary. Daily totals commit with the matching ledger update. Months aggregate those daily amounts before display rounding. Periods without assigned runtime are omitted. Existing lifetime totals remain intact on upgrade. Earlier checkpoints lack the interval data needed to reconstruct historical daily earnings.

The Settings price fields accept 0 through 1,000 THB/kWh in increments of 0.001. The next fresh sample applies the new price going forward. The ledger remembers the dashboard setting. An explicit CLI tariff overrides it for that launch until another dashboard edit. With neither setting, the example tariff is 4.30 THB/kWh.

The worker logs changes in thermal or telemetry warnings and input failures to standard error. The open dashboard also warns on loss of connection and expired observations. Normal external activity simply protects the card. Select **Enable browser alerts** to request desktop notifications for new warnings while the page remains open. Permission, browser support and operating system settings affect delivery. No external notification service is used.

Local API clients must send `X-GPUHarvest: shadow`. Read `GET /api/v1/shadow/reports` for both granularities. To save the base tariff, send JSON such as `{"tariff_milli_thb_kwh":4300}` to `POST /api/v1/shadow/tariff`. Use a trusted local machine because this header does not authenticate local processes.

## Schedules and device policies

Open [Settings](http://127.0.0.1:8788/settings) on the shadow dashboard. Both weekly windows are disabled initially. Save the form to apply all changes together on the next fresh sample. The worker continues evaluating rules with the browser closed while the worker and monitor are running. No hardware settings change.

- **Operating hours** allows one recurring time range on selected days. Use Bangkok time (UTC+7). Start is inclusive and end is exclusive. Monday 22:00 to 06:00 includes Tuesday before 06:00. Equal times allow 24 hours from each selected start. Outside the window, simulated work stops even during minimum dwell.
- **Time-of-use pricing** uses the same day and time rules independently. Supply your own peak and base prices. The example window has no utility calendar. Holidays follow the weekly rule. The base applies whenever peak pricing is disabled or outside the peak window. The active price drives the current 24-hour projection and subsequent observed ledger intervals. It does not forecast a blended day.
- **GPU limits** uses monitor indices. Disable a card, exclude peak periods, cap benchmark watts or set a minimum daily net estimate. Zero removes the corresponding numeric filter. Unconfigured GPUs follow global rules. Hardware health, resident processes and fresh inputs remain mandatory. Recheck policy mappings if the inventory changes.

The ledger stores the last saved settings. An explicit CLI tariff overrides only the base for that session. The legacy tariff route edits only the base. Use `GET /api/v1/shadow/settings` to read the full configuration and `POST` the entire edited JSON document with the same shadow header. Window days run Monday through Sunday, times are minutes from midnight, and prices and minimum net values use thousandths of a baht.

## Compare the next 24 hours

Open [Forecast](http://127.0.0.1:8788/settings#forecast) from the shadow dashboard. Edit the weekly windows, rates or GPU rules and select **Compare policies**. The preview compares your unsaved draft with the current settings. It cannot change assignments, history or totals. Only **Save settings** applies edits to the simulator.

Both simulations start idle at the next whole minute with one fresh snapshot of benchmark profiles, market prices, fees and device health. They hold those observations constant for 1,440 minutes. **Assume existing workloads finish** treats external devices as available in the preview only. Hot, unknown and stale devices stay protected. This scenario assumption is never saved.

Each minute uses the applicable Bangkok tariff, schedule, profile limits and switching rules. Both use zero switching costs. A losing or blocked minute stays idle and contributes zero. Each bar represents one hour from the forecast start. Select a bar for its net amounts. The amber strip shows draft peak periods. Best times are contiguous minutes tied for the highest positive net rate across the fleet. The displayed THB/hour is a rate, even for shorter windows.

The preview is a point-in-time estimate. It cannot predict market movements, future owner activity or actual earnings. Compare again for fresh inputs. An unavailable monitor or expired input blocks new previews.

For local API use, send JSON to `POST /api/v1/shadow/forecast` with the usual shadow header. Supply `draft` as a complete settings object and `assume_free` as a boolean. The response includes the start in Unix milliseconds, quote timestamp in Unix seconds, hourly net THB, totals and half-open intervals in minutes from the start.

## Historical policy backtests

Open [Backtesting](http://127.0.0.1:8788/settings#backtest). Edit pricing, weekly windows or GPU limits and select **Run 7 & 30 days**. The comparison uses the current policy and unsaved draft without writing settings, scheduling work or changing lifetime totals. Expand the 24-hour breakdown to inspect gaps and daily net differences.

While the shadow worker and monitor are connected, the SQLite ledger records new NiceHash and Bitkub quote pairs with the time first seen. The worker prunes prices older than 31 days on new observations. Expand **Daily prices** for local Bangkok calendar dates, BTC/THB bid ranges, sample counts and the last observed rates per algorithm. Keep the worker running to collect history. Fresh installations have no earlier prices.

Both rolling windows end at the last complete minute. Each minute uses the latest observation available at its start, only when valid through the entire minute and containing every required rate. Gaps reset switching history. Coverage includes idle decisions. Missing minutes contribute neither earnings nor expenses and are never extrapolated. The 24-hour breakdown is aligned to the rolling window.

The replay assumes all benchmarked devices were available. It applies the current fee and latest stored reference speeds and watts to historical prices, including dates before those measurements. Reference measurements remain usable for historical scenarios after the live freshness window expires. The live scheduler still requires fresh reports. Results estimate hypothetical hashpower sales and exclude actual pool payouts, downtime and historical owner activity.

Local clients can send the complete draft settings as JSON to `POST /api/v1/shadow/backtest` with the shadow header. The response contains coverage in minutes, both cost summaries, daily results and sampled prices. Bid values use satang and paying rates use femto-BTC per GH/s per day.

## Thermal holds and efficiency

The shadow dashboard shows sampled board watts and temperature alongside benchmark MH/s per watt. Compare efficiency within the same algorithm. The ratio uses the measured mean speed and mean board watts, including any resident load. It cannot predict a payout across algorithms.

The simulator holds a device at 72 °C or above. It checks recent monitor samples for spikes between polls and waits at least 30 seconds from the last observed high reading and for a reading of 65 °C or less. Missing temperature blocks eligibility. Normal health, schedule and owner checks still apply. These are application thresholds. Shadow mode cannot stop external miners or change clocks, fans or power limits.

The optional offline diagnostic also aborts when the current reading reaches at least 67 °C and increases by 3 °C or more from the previous poll. The nominal polling interval is 250 ms. Overshoot between samples remains possible.

## Pearl scenario

Choose **Use CoinGecko price** to request a [CoinGecko](https://www.coingecko.com/en/coins/pearl-research) THB quote for `pearl-2`, or type a manual price. The worker caches results for one minute. Quotes expire five minutes after the provider timestamp. A manual edit overrides a pending request. Enter daily PRL before fees, THB per PRL, board power and total fee percentage. If yield already includes a fee, exclude it from the fee input. The calculation holds the active tariff constant for one day. Break-even yield equals daily energy cost divided by the retained value per PRL. The flat-rate calculation runs in the browser.

Select one GPU and choose **Compare next 24 hours**. The local shadow worker simulates three alternatives using the same saved weekly settings, TOU rates and device limits.

- **Benchmark jobs** chooses among measured algorithms using a fixed market snapshot.
- **PRL only** applies the manually entered revenue, fees and power. The comparison rounds daily gross down to milli-THB, power up to whole watts and fees to the nearest basis point.
- **Automatic mix** adds the manual profile to the measured candidates. The simulator applies normal dwell and switching rules and leaves unprofitable minutes idle.

The comparison starts at the next whole minute. **Assume existing work finishes** makes external cards available for the preview only. Thermal holds still apply. PRL yield remains a manual assumption. The scenario cannot start a PRL miner. It never writes assignments, settings or ledger totals. Changing the inputs clears the result.

Local clients can send a JSON object with `device`, `gross_milli_thb_day`, `watts`, `fee_bps` and `assume_free` to `POST /api/v1/shadow/pearl` with the usual shadow header. The response includes projected costs, hourly net amounts and minutes per profile.

## Operator controls

**Pause simulation** persists in the shadow ledger. The worker applies the change on its next planning cycle. Resume checks current telemetry and policy restrictions again. This control cannot stop external processes. Local clients can post `{"paused":true}` or `{"paused":false}` to `/api/v1/shadow/pause` with the shadow header. Check the snapshot for the applied state.

Run `gpuharvest miner-check /path/to/lolMiner` to compare a local file with the pinned Linux 1.98a SHA-256 digest without executing it. A mismatch returns a nonzero exit code. The Linux offline benchmark independently verifies the bytes it stages. A match alone says nothing about GPU readiness or pool connectivity.

## Linux preflight

Build with `--features miner-bench`. Check each card before reserving it.

```sh
gpuharvest miner-preflight --gpu 0 --algorithm AUTOLYKOS2
gpuharvest miner-preflight --gpu 1 --algorithm ETCHASH
```

The command reads five NVML samples about 250 ms apart. JSON includes the GPU UUID,
free memory, start temperature margin, power limit, client PIDs and Linux process
start ticks. Keep the report local. An idle desktop still counts as a resident client.
A successful command means the check completed. Require `ready: true` and verify
the UUID before proceeding. A failed query or missing process identity means
readiness is unknown. Never reuse an old report as permission to launch.

The benchmark checks again at launch and tracks process start times to detect
PID reuse. It aborts on slow telemetry (one second per query), lost resident
contexts or an unexpected compute client. A watchdog enforces the outer deadline.
Run `python3 scripts/check-sandbox.py` on Linux to test Bubblewrap parent loss
using a short sleep process without GPU access. The test kills only its own
Python helper and waits for the sandbox output pipe to close.

## Share observations

```sh
gpuharvest miner-shares < session.log
```

The command accepts up to 16 MiB from standard input. It counts recognized
lolMiner lines such as `GPU 0: Share accepted (94 ms)` and `GPU 0: Share rejected`.
It returns per-miner device counts, maximum observed acceptance latency and a
count of unrecognized share lines. ANSI colors are stripped. The report omits
raw text, pool addresses and credentials. Keep original logs private.

A miner-local device number can differ from the physical NVML index inside a
sandbox. Use a single session per report. Repeated lines count repeatedly.
Missing lines and unsupported formats can undercount activity. Compare against
pool records separately before drawing conclusions about payment.

## Controller lifetime

For an offline benchmark managed over a pipe, add `--stop-on-eof` to
`miner-bench --execute`. The controller must keep standard input open.
Closing the pipe or a read error tells the watchdog to stop the sandbox,
including during CUDA initialization. The observer notices the stop on
its next poll. A blocked driver query can delay the final release report.
No heartbeat is inferred from an open pipe. An undetected network failure
still relies on the hard deadline.

Use `gpuharvest cuda-control pause` under the same user and state directory
to pause local diagnostic workers. This persists across launches.
`gpuharvest cuda-control resume` clears the pause after release and starts
nothing. Shadow simulation has an independent pause button.

The shadow dashboard shows memory, utilization and client counts. A process
can own both graphics and compute contexts, so the two counts can overlap.
The browser receives aggregate counts only. Zero utilization alone does
not establish that the GPU is free.

### Hardware validation

In two separate offline ETCHASH initialization trials, an operator explicitly
allowed the previously identified idle desktop clients. The controller closed
stdin after the first observed VRAM increase above 1 GiB. Both runs returned
the expected disconnect error and produced no benchmark estimate.

| Device | Observed VRAM during trial → after (MiB) | Baseline observed by | CLI returned after EOF |
| --- | --- | --- | --- |
| 0 | 3,211 → 160 | 180 ms | 217 ms |
| 1 | 3,629 → 578 | 117 ms | 309 ms |

Each row is a single observation. Sampling and command overhead are included.
The post-run check matched the original UUID, client PIDs and start ticks,
free memory and power limit. These measurements cover startup cancellation.
Sustained load and owner arrival require separate measurements.
