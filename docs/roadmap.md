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

## Current limits

Simulation uses exclusive leases and manual time. The Linux NVML viewer is read-only. Mining lab uses synthetic profiles. The separate market page can price real measurements. Pool adapters, unattended workload supervision, payout accounting, live workload recovery, tuning and automated service installation remain deferred. Shadow decisions never reach hardware or change the scenario journal.
