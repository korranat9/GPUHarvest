# GPUHarvest

[![CI](https://github.com/korranat9/GPUHarvest/actions/workflows/ci.yml/badge.svg)](https://github.com/korranat9/GPUHarvest/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-006d54)](LICENSE)

**A local GPU scheduler that puts your workloads first.** Explore how background jobs can yield to games, media and inference without interrupting work that needs protection.

GPUHarvest is an early Rust prototype. The scheduler runs against simulated devices. A separate Linux diagnostic can read NVIDIA telemetry on demand. There is no live workload execution, mining, tuning or cloud service.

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

## What works today

| Capability | Behavior |
| --- | --- |
| Exclusive leases | A group is granted in one step. Each GPU must have enough memory on its own. |
| Owner priority | Only simulated background work can be asked to yield. Unknown activity blocks new grants. |
| Recovery | Expiry and simulated restarts require confirmation before reuse. Stale generations are rejected. |
| Reproducible decisions | An explicit clock, stable ordering and a SQLite event journal make requests replayable. |
| Local tools | CLI, scenario viewer and an optional bearer-authenticated simulation API. |
| Linux diagnostic | `cargo run --locked -- inspect` reads one sample from `/usr/bin/nvidia-smi`. Output contains device UUIDs. Redact before sharing. |

The simulator uses two synthetic 16 GiB devices. The diagnostic was exercised on Linux x86-64 with two RTX 5060 Ti cards. Its readings never enter the scheduler. Hardware support beyond that check is unverified.

## Where to go next

- [CLI walkthrough and local API](docs/usage.md) · Run a reservation, simulate a fault and verify recovery.
- [Architecture decision](docs/adr/0001-simulator.md) · Review the scheduling and safety boundaries.
- [Roadmap](docs/roadmap.md) · See the path toward live monitoring and owner-approved automation.
- [Contributing](CONTRIBUTING.md) · Add a reproducible scenario or test a safety property.
- [Security](SECURITY.md) · Report a vulnerability privately.

Licensed under [Apache-2.0](LICENSE). Third-party components retain their own licenses.
