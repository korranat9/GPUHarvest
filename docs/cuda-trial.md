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

## Watch and pause a run

Use the same account and state directory for all commands. In one terminal, run `gpuharvest monitor --show-trial`. Open the local dashboard, then execute the trial in another terminal. The monitor only displays observations. Closing the browser or the monitor has no effect on a running trial.

```sh
target/debug/gpuharvest cuda-control status
target/debug/gpuharvest cuda-control pause
# Wait for the trial to exit, then inspect the result.
target/debug/gpuharvest cuda-control status
target/debug/gpuharvest cuda-control resume
```

Pause blocks new trials, including preflight, and requests cancellation of active work. The supervisor checks the marker between samples, closes both input pipes and checks memory and resident clients. A successful pause command acknowledges the marker. Wait for the supervisor to finish before resuming. Resume clears the marker and never starts work. The simulator's separate `pause` and `resume` commands affect only the journal.

| Last phase | Interpretation |
| --- | --- |
| `preflight`, `running`, `draining` | Setup, an active pair or a handoff in progress |
| `complete` | All three stages and releases verified |
| `stopped` | Trial ended early. Both device baselines were confirmed. |
| `aborted` | Failure without a confirmed release, including preflight failure |
| `interrupted` | An unfinished snapshot is at least five seconds old or the clock moved behind the update. Check the host. |

State lives in `$XDG_STATE_HOME/gpuharvest/cuda`, defaulting to `~/.local/state/gpuharvest/cuda`. Use a private local filesystem. The latest report is replaced on each execution. Its typed fields exclude device UUIDs, client IDs and error text. The pause marker persists across process restarts. Keep the directory intact while a trial is active.

## Measurements

Each verified stage includes the following fields in assignment order.

- `mean_kernel_us` is the mean CUDA event interval around each kernel launch. It includes the first batch and excludes host validation, transfer back to the host and deliberate waits. Results depend on clocks, driver scheduling and other clients.
- `board_energy_mj` integrates NVML power over `window_ms` using the actual interval between adjacent readings. A gap of one second or longer aborts the measurement. Both idle power and other clients contribute. Short sampling windows and sensor averaging limit accuracy.
- The dashboard multiplies total measured millijoules by the entered THB/kWh rate and divides by 3,600,000,000. The calculation runs in the browser for verified windows only. It excludes setup, release and the rest of the host. These values cannot predict mining revenue.

## Optional failure drill

On a dedicated test host, this ignored integration test starts two small CUDA trials, pauses one and terminates its own second supervisor to test pipe closure. It compares original process sets, power limits and free memory after each exit. The test uses a temporary directory and leaves the normal report intact.

```sh
GPUHARVEST_TEST_CUDA=dedicated cargo test --locked -p gpuharvest --features cuda-trial \
  --test cuda_supervision -- --ignored
```

Use `GPUHARVEST_TEST_CUDA=allow-resident` only when authorized to share both cards with idle clients. A driver stall can delay cleanup. If a check fails, inspect device state before repeating the drill.
