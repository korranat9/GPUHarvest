# Live NVIDIA monitor

The Linux monitor reads the installed NVIDIA Management Library (NVML). It never starts jobs or changes device settings. It runs as the current user, independently of the simulation journal.

## Run locally

Build on a Linux host with Rust, a native C toolchain and an NVIDIA driver that provides NVML. From the checkout, run the following commands.

```sh
cargo build --locked --release
./target/release/gpuharvest monitor --port 8787
```

Open [the monitor](http://127.0.0.1:8787/). Select **Power**, **VRAM**, **GPU use** or **Temperature** to change the chart. Use **Handoff** or **Mining lab** for isolated simulations. Stop the monitor with Ctrl+C.

### Optional diagnostic panel

Add `--show-trial` to display [the latest CUDA trial](cuda-trial.md) from this user's private state directory. The panel shows assignment changes, verified batches, timing, estimated board energy and a browser-only cost calculator. No CUDA compiler is needed to view a report. The trial CLI runs separately. Existing clients stay protected in the monitor throughout the experiment.

With this option, `/api/v1/telemetry` includes `trial.paused` and `trial.last`. A missing report yields a null last run. An unreadable report sets `trial_unavailable` while GPU readings remain available. The option is off by default.

## View a remote host privately

Start the monitor on the Linux host as above. Open a second terminal on your workstation and replace `gpu-host` with your SSH alias.

```sh
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:18787:127.0.0.1:8787 gpu-host
```

Visit [the local end of the tunnel](http://127.0.0.1:18787/). The server listens only on the remote loopback address. Local processes on either machine can read the forwarded metrics. Use trusted hosts. Never publish the port through a proxy.

## Interpret a reading

| Display | Meaning |
| --- | --- |
| Protected | NVML reports a compute or graphics process, or an active engine. A process can hold memory at 0% GPU utilization. |
| Cooling | Temperature reached 72 °C. The warning clears after the sensor reports 65 °C or less. This is a display rule, with no fan or power control. |
| Unknown | Required readings are missing or inconsistent. Unavailable metrics display as a dash. |
| Quiet | No processes or engine activity were reported in this sample. This observation cannot authorize a job. |
| Disconnected | The sample expired or the device inventory or connection is unavailable. The viewer retries automatically. |

GPU power is the driver reading for each board. It excludes the rest of the system. The limit is the configured device limit. Memory I/O reports activity during the sample window and VRAM reports used capacity. Fan 0 is the first fan reported by NVML. A single process may hold both compute and graphics contexts. The unique count deduplicates them per device.

## Read the API

```sh
curl -fsS -H 'X-GPUHarvest: monitor' http://127.0.0.1:8787/api/v1/telemetry
```

The endpoint accepts loopback Host names and requires the request header above. The header is a browser request check, not a credential. The response includes a sequence number, Unix sample time in milliseconds, driver version, current metrics and up to 60 points per device. Power uses milliwatts, memory uses MiB, temperatures use degrees Celsius and utilization uses percentages. Unsupported readings are JSON null. Device UUIDs and process identifiers stay in memory on the host.

The sampler targets one reading per second. All clients share the same sampler. HTTP 503 indicates the absence of a fresh snapshot. After an inventory change the original device set must return, or the operator must restart the monitor to accept the new set. If startup fails, check driver availability and device permissions with `nvidia-smi`. Do not elevate the monitor to root.

## Optional hardware check

Only on a machine where you have permission to query the GPUs, compare live device UUIDs, models, total memory and power limits with the independent diagnostic.

```sh
cargo test --locked -p gpuharvest verify_inventory -- --ignored --nocapture
```

This test is excluded from ordinary CI. It requires `/usr/bin/nvidia-smi`. The one-shot `inspect` command prints raw UUIDs, so redact its output before sharing.
