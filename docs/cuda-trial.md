# Try a real CUDA handoff

This optional Linux command runs two fixed diagnostics on exactly two NVIDIA GPUs. It exercises placement, priority reclaim, a paired grant and recovery in about eight seconds. Use an authorized host where a short burst of shared GPU activity is acceptable. Keep latency-sensitive workloads on separate devices.

## Build and check

Use an unprivileged account with access to NVML, an executable temporary directory and a recent CUDA toolkit. Build on the target machine. The CUDA compiler targets the native GPU architectures and embeds the worker in the CLI. Default builds and CI need no CUDA toolkit.

```sh
# Omit this line when nvcc is already on PATH.
export NVCC=/usr/local/cuda/bin/nvcc
cargo build --locked --features cuda-trial
target/debug/gpuharvest cuda-trial
```

The last command checks inventory and samples both devices for one second. It launches no CUDA workers. By default, any resident compute or graphics client blocks the trial. On a machine dedicated to the test, run the following command.

```sh
target/debug/gpuharvest cuda-trial --execute
```

If you have permission to share both cards with idle resident clients, add `--allow-resident` to each invocation. The sharing flag alone only runs preflight. Even a light test can compete with another workload between observations.

```sh
target/debug/gpuharvest cuda-trial --allow-resident
target/debug/gpuharvest cuda-trial --allow-resident --execute > trial.json
```

Run [monitor](monitoring.md) separately to watch memory and client counts. Expect occupied cards to stay marked as external. The monitor has no access to trial controls.

## Read the result

The JSON lists cards by driver index and assignments in placement order. Each entry in `verified_batches` corresponds to the assignment at the same position. Each batch produces 262,144 unsigned integers in a 1 MiB CUDA buffer. The CPU checks every value. A separate CUDA context consumes additional memory.

| Stage | Card with more initial free memory | Other card | Scheduling event |
| --- | --- | --- | --- |
| Background | Affine vector | Matrix transpose | Two independent grants |
| Paired | Matrix transpose | Affine vector | One higher-priority request reclaims both slots |
| Recovery | Affine vector | Matrix transpose | Two fresh grants after paired release |

The paired request uses the inference priority. The kernels remain diagnostics. Workers restart on the new cards with fresh data. The command does not migrate application state or benchmark inference.

`drain_ms` measures time from requesting reclaim or release through process exit, memory checks and planner verification. Startup of the next pair is outside this interval. `peak_delta_mib` is the largest sampled drop in free memory rounded up. A zero `final_delta_bytes` means the original amount of free memory was restored.

## Guard conditions

- Require default compute mode, at least 2 GiB free per device, temperature below 65 °C, GPU and memory utilization at most 5% each and idle video engines.
- Check UUIDs, power limits and the original compute and graphics process sets throughout the trial. Only the assigned child may add a compute context. Reject a sampled memory increase over 512 MiB per card.
- Poll roughly every 100 ms during execution. Missing or slow samples, failed verification or a timeout stop the trial. Check stderr and the resident workload before retrying. No automatic retries or tuning occur.
- A lock covers concurrent invocations of the same executable. Other builds and GPU clients can still run. These checks depend on driver visibility and cannot guarantee isolation.

## Hardware check

Two runs on Linux x86-64 with two GeForce RTX 5060 Ti cards and CUDA 13.2 completed all three stages. The second run verified 62 batches across six workers. Each card used up to 136 MiB of additional sampled memory and returned to its initial free memory after each stage. Drain checks took 102–112 ms. These are observations from one host. Timing and memory overhead vary by system.

See [the design decision](adr/0004-cuda-trial.md) for the execution boundary.
