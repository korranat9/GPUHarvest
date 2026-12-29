# Automation dry run

Use the [dry run](http://127.0.0.1:8787/dry-run) in either `serve` or `monitor` mode to run an experiment. This page uses two fictional GPUs, the [mining fixture](../examples/mining.json) and a virtual clock. It cannot read the live monitor or issue hardware commands.

## Give both GPUs to inference

1. On the first visit the clock is six minutes into an example. Each card has finished a five-minute idle wait and run a background profile for one minute. **Reset** starts from zero instead.
2. Select **Inference · Both GPUs** and click **Reserve**. The owner request is pending while both jobs drain.
3. Click **Confirm stop** for just one background job. The cleared device stays reserved. Confirm the second stop to grant both cards together.
4. Click **Release** on the inference lease and then **Confirm stop**. Click **+5 min**. The required idle period has elapsed, but the fictional quote is now too old.
5. Click **Refresh quote**. The scheduler reassesses both cards at the latest simulated price. Inspect **Decision history** for the sequence.

**Load example** replays a complete handoff with one extra minute of inference. **Undo** removes the last user action, including any time boundaries it crossed. **Restart** simulates a scheduler restart. It invalidates existing generations and preserves a manual pause. It never restarts the host or the monitor.

## Try a change in profitability

From **Reset**, advance five minutes and then one minute. Select **Amber** and **125%** under **Market inputs**. Refresh the quote. The running Cobalt job on GPU 0 is still within its minimum dwell time. Refresh the same quote after five more minutes, then advance four minutes. A change can now be requested. Confirm the stop, refresh the boosted quote and advance five clear minutes to see the new choice.

Each quote starts from the original fictional rates and multiplies the selected profile, leaving the other profile at baseline. Refresh before the 600-second expiry to avoid a stale quote. Profile selection uses the [same comparison rules](usage.md#mining-lab) as the mining lab. The dry run derives incumbents and dwell times from actual simulated grants.

## Accounting

The cards explain decisions based on a 24-hour estimate. The ledger covers only elapsed virtual time. A new start incurs its full entry cost even if the job stops a minute later, so a positive estimate can coexist with a negative balance. Gross revenue and fees accrue while a background job is granted. Power continues at the modeled incremental rate during draining and verification until the stop is confirmed. Owner workload costs are outside this ledger.

The report stores energy in watt-seconds and money in millionths of a baht. The simulation integrates the daily rates over each interval, rounding accumulated gross down and expenses up at reporting time. Tariff changes affect future intervals only. These estimates do not represent payouts or a measured electricity bill.

## Reproduce a session

**Export JSON** downloads the action sequence. Replay it with the same version of GPUHarvest and its bundled fixture. The CLI prints the final snapshot, per-device ledger and decision history.

```sh
cargo run --locked -- simulate
cargo run --locked -- simulate examples/dry-run.json
cargo run --locked -- simulate gpuharvest-dry-run.json
```

The first two commands use the bundled example. The last command expects your exported file in the working directory. The tab saves actions in session storage. Export before closing the tab or replacing the session. Neither the CLI nor the web endpoint writes to the SQLite simulator journal.

`GET /api/v1/simulation/dry-run` returns the example. POST an object containing up to 64 actions to the same path to replay from a clean virtual host. Domain errors return HTTP 422. The HTTP body limit is 8 KiB.

| Action | Inputs and behavior |
| --- | --- |
| `advance` | `seconds` from 1 to 3,600. Crossed deadlines are evaluated in order. |
| `reserve` | `profile` of game, media or inference and a `gpus` array of device IDs. Each request needs 8,192 MiB per card and expires after 30 minutes. |
| `release`, `verify` | The lease `id` and current `generation` from the latest snapshot. Release cancels a pending request or starts draining. Verify models a confirmed stop. |
| `observe` | `gpu` and `health` of ready, external, hot, unknown or stale. |
| `pause` | Boolean `paused` affects background work only. |
| `quote` | `revenue_percent` from 0 to 500 and optional `target` of Amber or Cobalt. An omitted or null target affects both. |
| `tariff` | `milli_thb_kwh` from 0 to 1,000,000. |
| `restart` | No arguments. Outstanding grants require fresh verification. |
