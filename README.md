# GPUHarvest

[![CI](https://github.com/korranat9/GPUHarvest/actions/workflows/ci.yml/badge.svg)](https://github.com/korranat9/GPUHarvest/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-006d54)](LICENSE)

**A local GPU scheduler that puts your workloads first.** Explore how background jobs can yield to games, media and inference without interrupting work that needs protection.

GPUHarvest is a Rust development preview. Monitor real NVIDIA GPUs on Linux and try scheduling policies with synthetic workloads on Linux, macOS or Windows. Live monitoring is read-only. No miner, tuning service or cloud account is required.

**Linux preview** · [Build and try the Debian package](docs/linux.md) or extract it without installing. The package includes an optional user service for the read-only monitor. Installation leaves the service stopped.

## Choose a mode

| Command | What opens |
| --- | --- |
| `cargo run --locked -- serve --market` | Compare measured or simulated performance with public NiceHash and Bitkub quotes on the [Market page](http://127.0.0.1:8787/market). |
| `cargo run --locked -- setup` | Check Linux GPU visibility, client activity and local configuration. Print suggested next steps without changing settings. |
| `cargo run --locked -- shadow --monitor-port 8787` | [Simulate automatic assignments](docs/market.md#shadow-scheduler) using a running monitor with market quotes and benchmark reports. Chart daily and monthly estimates, export CSV, [schedule operating hours and set per-GPU limits](docs/market.md#schedules-and-device-policies), [compare 24-hour TOU forecasts](docs/market.md#compare-the-next-24-hours), [backtest policies over 7 and 30 days](docs/market.md#historical-policy-backtests), enable alerts and [resume from SQLite](docs/market.md#history-and-recovery). |
| `cargo run --locked -- monitor` | A Linux dashboard with per-GPU power, temperature, utilization, VRAM, video engines and process counts. The last minute stays in memory. |
| `cargo run --locked -- serve` | A hardware-independent viewer for the handoff replay and mining lab. |
| `cargo run --locked -- simulate` | Replay a multi-GPU owner handoff, interrupted background work and recovery. Print the decision history and simulated ledger. |
| `cargo run --locked -- compare` | A one-day comparison of two fictional mining profiles per simulated GPU, printed as JSON. |

For a real two-card experiment, see [Run a CUDA handoff](docs/cuda-trial.md). The optional Linux build runs two checked kernels, swaps their placements under a paired lease and restores the initial assignments. Execution requires an explicit CLI flag. Use `monitor --show-trial` to watch placement and inspect per-stage timings and energy estimates. Use `cuda-control pause` to stop a trial and block new ones.

Both viewers use [127.0.0.1:8787](http://127.0.0.1:8787) by default. Run one at a time or pass `--port`. See the [monitor guide](docs/monitoring.md) for remote viewing over SSH and an optional hardware check.

## Try the handoff

Two background jobs are running when an inference request arrives. It needs **both** GPUs. Can the scheduler give it one card while the second job is still draining?

With [rustup](https://rustup.rs/) and a native C toolchain installed, run these commands. The repository pins Rust and builds SQLite from source. No GPU or Node.js installation is required.

```sh
git clone https://github.com/korranat9/GPUHarvest.git
cd GPUHarvest
cargo run --locked -- doctor
cargo run --locked -- serve
```

Open [127.0.0.1:8787](http://127.0.0.1:8787). Click **Next** once to see the first GPU clear. Inference stays pending. Click again to grant both GPUs together. Use **Policy draft** to check memory and lease limits without saving changes.

![GPUHarvest showing two simulated GPUs draining before an inference lease can start](docs/handoff.png)

The viewer plays a [bundled scenario](examples/handoff.json). To inspect every decision in JSON or use a custom scenario, run the same planner from the command line.

```sh
cargo run --locked -- replay examples/handoff.json
cargo run --locked -- --dry-run request render --profile inference --gpus sim-0,sim-1 --memory-mib 8192
```

## Measure and compare hashpower

[Follow the market guide](docs/market.md) to read a local Rigel API, replay two synthetic recordings or benchmark an explicitly approved lolMiner binary offline on Linux. Public price requests require an explicit market command or flag. Reports show estimated 24-hour costs and margins. Use the [supervised trial guide](docs/live-trial.md) for read-only pool records and the separate opt-in Linux feature for bounded live mining. GPUHarvest never creates wallets or initiates payouts.

## Simulate a mining decision

Open **Mining lab** and raise the tariff to 10 THB/kWh. Both fictional devices should stay idle. Reset the example, then simulate a protected owner workload on one GPU. The other GPU makes its own independent choice.

![Synthetic costs and profile choices for two simulated GPUs](docs/mining-lab.png)

[Review the comparison rules](docs/usage.md#mining-lab) or edit the [fixture](examples/mining.json). There is no connection to a pool or wallet, and no workload is started.

## Follow a decision over time

Open [Dry run](http://127.0.0.1:8787/dry-run) from either viewer. Reserve both simulated cards for inference, confirm the background stops one at a time and watch the owner request take both devices. Change the tariff, inject a device fault or let a quote expire. The ledger accounts for each start and the time spent running and draining.

[Walk through the experiment](docs/dry-run.md) or export a session and replay it from the CLI. All experiment inputs stay separate from live NVIDIA readings.

## What works today

| Capability | Behavior |
| --- | --- |
| Exclusive leases | A group is granted in one step. Each GPU must have enough memory on its own. |
| Owner priority | The simulator reclaims synthetic leases. The optional CUDA trial can stop only its own workers. |
| Recovery | Expiry and simulated restarts require confirmation before reuse. Stale generations are rejected. |
| Reproducible decisions | An explicit clock, stable ordering and a SQLite event journal make requests replayable. |
| Local tools | CLI, scenario viewer and an optional bearer-authenticated simulation API. |
| Linux diagnostic | `cargo run --locked -- inspect` reads one sample from `/usr/bin/nvidia-smi`. Output contains device UUIDs. Redact before sharing. |

The simulator uses two synthetic 16 GiB devices. The NVML monitor was tested on Linux x86-64 with two RTX 5060 Ti cards. The hardware check matched both devices to the independent diagnostic by UUID, model, memory and power limit. The separate shadow scheduler uses live observations and a separate local SQLite ledger for simulated assignments. The scenario journal remains synthetic. Other hardware remains unverified.

## Where to go next

- [CLI walkthrough and local API](docs/usage.md) · Run a reservation, simulate a fault and verify recovery.
- [Architecture decision](docs/adr/0001-simulator.md) · Review the scheduling and safety boundaries.
- [Roadmap](docs/roadmap.md) · See the remaining work toward owner-approved automation.
- [Contributing](CONTRIBUTING.md) · Add a reproducible scenario or test a safety property.
- [Security](SECURITY.md) · Report a vulnerability privately.

Licensed under [Apache-2.0](LICENSE). Third-party components retain their own licenses.
