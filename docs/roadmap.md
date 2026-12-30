# Roadmap

This is a development preview. Each stage needs its own tests and review before hardware support is advertised.

| Stage | Focus | Exit evidence |
| --- | --- | --- |
| Foundation · implemented | Exclusive leases, simulated owner reclaim, SQLite, replay, CLI and local viewer | Portable tests, property checks, stale event rejection and reproducible crash scenarios |
| Linux observation · current | Read-only NVIDIA provider and external process detection | Compare UUIDs and samples with independent diagnostics. Missing or stale observations block background eligibility. |
| Mining lab · current | Synthetic per-device comparisons, tariff, fees, idle fallback and switching rules | Test pause, losses, stale quotes, owner activity and minimum dwell with fixtures. |
| Automation dry run · current | Integrated synthetic job selection, owner reservations, explicit drain confirmations and an elapsed-time ledger | Reproduce handoff, restart, pause, tariff and quote expiry with a single exported session. |
| [CUDA handoff](cuda-trial.md) · experimental | Bounded two-device allocation, paired reclaim and restoration on Linux | Verify placement by UUID and child identity, check kernel results and confirm memory return after every drain. |
| [Diagnostic supervision](adr/0005-trial-observation.md) · experimental | Persistent pause, live stage reports, CUDA event timing and board energy | Pause a real run and test supervisor loss. Verify both original client sets, memory and power limits after each exit. |
| [Linux preview package](linux.md) · experimental | First-run checks, offline simulation and optional user monitor | Build and extract a Debian package, smoke-test the binary and validate the user unit. |
| [Market and miner measurements](market.md) · experimental | NiceHash and Bitkub feeds, Rigel observation, isolated offline lolMiner benchmark | Two algorithms measured on two NVIDIA cards. Test stale quotes, protected clients, fee arithmetic and loopback schema handling. |
| [Shadow scheduler](market.md#shadow-scheduler) · experimental | Simulated assignments from a live monitor, market rates and measured profiles | Test per-device owner reclaim, recovery, switching thresholds, missing samples and quote expiry. |
| [Shadow ledger](market.md#history-and-recovery) · experimental | SQLite assignment history, per-device estimates and recovery | Test process loss, atomic rollback, owner activity on restart and exclusion of downtime. |
| Opt-in automation · deferred | Explicit approvals, process supervision, thermal limits, measured costs and background job selection | Validate stop, restart, opt-out and loss of telemetry on approved hardware. Publish methods and limitations. |
| Owner integrations | Inference, media and gaming lifecycle, Windows pilot | Exercise cancellation, simultaneous clients and measured handoff latency. |
| Energy and extensions | Tariffs, solar and battery policies, versioned adapters | Replay failure cases before enabling decisions from external inputs. |

## Phase 1 checklist

- [x] Compare measured profiles using market quotes, weekly schedules, time-of-use prices and per-device policies.
- [x] Persist shadow history and pause state. Review daily and monthly estimates, 24-hour previews and 7/30-day replay coverage.
- [x] Add optional PEARL pricing for scenario comparison. Yield and power still require operator input.
- [x] Verify a pinned executable offline. A separate supervised Ergo pool trial observed one accepted share and a protective stop. This establishes connectivity only.
- [x] Build a single-device preflight report covering UUID, client identities, thermal headroom, free memory and telemetry age. Reject unknown clients by default.
- [x] Exercise the offline watchdog with sleep workers, simulated client arrival, stale readings and cancellation. Check sandbox parent loss on Linux.
- [x] Summarize accepted and rejected share messages from private logs without storing raw text.
- [x] Verify offline controller disconnect during CUDA initialization on two physical GPUs. Test persistent pause and restart refusal with an isolated worker.
- [x] [Verify owner arrival during real hashing](live-trial.md) on two GPUs individually and read pool counters on demand.
- [x] Verify persistent operator pause during a hardware session and recovery without automatic live restart.
- [x] Verify explicit opt-in, emergency stop and owner reclaim on hardware. Compare client identities, memory and power limits before and after each run.
- [x] Keep separate, account-scoped pool snapshots in SQLite and show previous observations across dashboard restarts.
- [ ] Reconcile accepted and rejected shares with pool records and measured energy before reporting realized income. Keep estimates separate.

## Current limits

Simulation uses exclusive leases and manual time. The Linux NVML viewer is read-only. Mining lab uses synthetic profiles. The separate market page can price real measurements. Additional pools, unattended workload supervision, payout accounting, live workload recovery, tuning and automated service installation remain deferred. Shadow decisions never reach hardware or change the scenario journal.
