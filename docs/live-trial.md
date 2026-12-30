# Supervised Ergo trials

This Linux experiment is independent of the shadow scheduler. The default
build excludes live execution. A trial consumes power and shares the host
network. Bubblewrap isolates the process tree and filesystem but does not
filter outbound destinations. Only run a trusted binary on your own hardware.
The third-party executable is not distributed here.

## Readiness and control

1. Build with `cargo build --locked --features live-trial`. Install Bubblewrap
   and a compatible NVIDIA driver. Use the pinned Linux lolMiner 1.98a binary.
2. Store only a verified public Bitcoin mainnet receiving address in a private
   file outside the repository. The input filter checks shape, not ownership
   or checksum. Never provide wallet recovery data. The payout address is
   visible to the pool and may be visible to local process inspection.
3. Run `gpuharvest miner-preflight --gpu 0 --algorithm AUTOLYKOS2` and review
   the UUID and resident clients. A busy card or incomplete reading blocks launch.
4. Preview the fixed 2Miners Ergo Asia TLS configuration with the command below.
   The CLI needs a physical GPU UUID. No arbitrary miner flags are forwarded.

```sh
gpuharvest miner-live --gpu 0 --uuid "$GPU_UUID" \
  --binary "$MINER" --address-file "$PUBLIC_ADDRESS_FILE" --seconds 30
```

Only add `--execute` when prepared for live mining. Keep stdin open.
By default any resident process blocks the trial. If sharing with specific
idle clients is acceptable, pass their complete comma-separated PID list
using `--resident`. Recheck identities before each invocation. The controller
checks start ticks during the session. One trial runs at a time per state
directory. There is no automatic restart.

- Close stdin or issue `gpuharvest cuda-control pause` under the same account
  and state directory. Resume only clears the persistent pause.
- The worker has a 10–90 second budget and a one-second watchdog margin.
  Hardware queries can delay reporting. A network failure without EOF may
  take until the deadline. New GPU clients, missing telemetry, rapid heating,
  temperature at 72 °C or free memory at or below 2 GiB interrupt work.
- A successful owner handoff reports `new_client`. Release time starts at
  detection and ends when the miner identity disappears from NVML.
  Resident memory may remain in use. Board energy includes other clients.
  A share observation is not evidence of payment.

## Account checks

Run `gpuharvest pool-status --address-file "$PUBLIC_ADDRESS_FILE"`.
Alternatively set `GPUHARVEST_POOL_ADDRESS_FILE` to the file path when starting
shadow and select **Check pool records**. Account checks send the public
address to the fixed HTTPS endpoint. The dashboard caches checks for one minute
and expires records five minutes after the pool timestamp. It returns selected
counters and raw provider amounts without worker names or wallet addresses.
Missing fields stay unknown. Payment counts and rolling rewards are account-wide.
Do not sum overlapping windows or infer BTC received from Ergo share counts.

## Reproduction and limitations

Compile `scripts/owner-probe.cu` with `nvcc -arch=native`. During an attended
trial, start the probe separately with `CUDA_VISIBLE_DEVICES` set to the same
UUID. It verifies 80 batches over about four seconds. Compare client identities,
free memory and power limits before and after the probe exits.

| Trial | Last speed (MH/s) | Peak °C | Detection to release | Probe launch to controller return |
| --- | ---: | ---: | ---: | ---: |
| First card | 118.88 | 66 | 190 ms | 464 ms |
| Second card | 118.87 | 63 | 155 ms | 364 ms |

These were individual short runs, one GPU at a time, with the probe starting
after positive hashing activity. Earlier attempts on the first card stopped
during rapid startup heating. The successful retry started after cooling to
38 °C with automatic fan control. Both probes finished with correct results,
the original clients and limits matched, and memory returned to baseline.
Neither short run recorded a new accepted share. Long-duration behavior,
simultaneous mining and payout reconciliation remain unverified.

A separate operator pause trial on the second card returned in 218 ms from
request to CLI exit. Another invocation using the same isolated state directory
refused to start. This tested process restart, not a host reboot.

## Pool history

Each successful dashboard check records the provider timestamp and filtered
account data in the local shadow ledger. The UI shows the current observation
and up to nine earlier checks after a fresh request. Multiple reads of the same
timestamp produce one entry. Older timestamps are rejected, including after a
restart. A SHA-256 digest of the configured address groups records. Protect
the database as private account data. The CLI check does not write history.

Check **Last share** and the provider timestamp before comparing an observation
with a run. Pool counters can include unrelated workers and rolling windows.
An unchanged payment count does not establish that a reward is due. Confirm
payments in your own wallet before recording received funds.

Select an earlier observation to compare counters with the latest check.
A decrease may reflect a reset or a rolling window. **Export pool checks**
downloads up to ten observations in UTC with raw amounts. Unreported amounts
are blank. The export excludes the address, account digest and worker names.
