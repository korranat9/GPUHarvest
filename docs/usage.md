# Simulator guide

Run commands from the repository root. Use `cargo run --locked -- --help` to list commands. After the initial dependency fetch, add `--offline` before the standalone `--` for offline builds.

## Reproduce a handoff

Start with a fresh database path. All times are virtual seconds. Each successful change returns a JSON snapshot. Find the current generation in `leases.<id>.generation` before acting on a lease.

```sh
cargo run --locked -- --db demo.db request batch --profile background --gpus sim-0 --memory-mib 4096
cargo run --locked -- --db demo.db request game --profile game --gpus sim-0,sim-1 --memory-mib 8192
cargo run --locked -- --db demo.db verify batch 2
cargo run --locked -- --db demo.db renew game 3 60
cargo run --locked -- --db demo.db advance 60
cargo run --locked -- --db demo.db verify game 5
cargo run --locked -- --db demo.db status
```

| Revision | Expected state |
| --- | --- |
| 1 | The background lease holds `sim-0`. |
| 2 | The game waits. The background lease starts draining with generation 2. |
| 3 | The simulated observer confirms the drain. Both GPUs go to the game. |
| 4 | Renewal sets a new deadline 60 seconds from the current virtual time. |
| 5 | The deadline passes. The game still holds both GPUs in `verifying`. |
| 6 | Confirmation frees both GPUs. The released leases remain visible for audit. |

Use `release ID GENERATION` to cancel a pending request or begin draining a granted one. Use `verify` only to model an actual drain completion. A confirmation in this simulator is synthetic. It has no authority over OS processes.

The default journal is `gpuharvest.db` in the working directory. A CLI invocation continues the same virtual session. Use `restart` to simulate a crash boundary. Starting the authenticated API also fences outstanding grants. Reopening a journal never advances time implicitly.

## Inputs and policy

- Request IDs are idempotency keys. Use 1–48 ASCII letters, digits, underscores or dashes. Repeating an identical request returns current state. Reusing the ID with a changed payload fails.
- Profiles in descending priority are `game`, `media`, `inference`, `background`. Only the last can be automatically drained. Pending requests also expire.
- Memory is in MiB per GPU. Each simulated GPU has 16,384 MiB. The default reserve is 512 MiB. Maximum TTL defaults to 86,400 seconds.
- `pause` drains background leases and prevents new background grants until `resume`. It persists across restarts.
- `--dry-run` previews a transition without writing to the journal. `replay` takes a JSON array and always starts with a clean in-memory fixture.
- `apply` accepts a single JSON event. Device health can be `ready`, `external`, `unknown`, `stale` or `hot`. Policy changes require no outstanding leases.

```sh
cargo run --locked -- apply '{"op":"configure","policy":{"reserve_mib":1024,"max_ttl_s":3600}}'
cargo run --locked -- apply '{"op":"observe","gpu":"sim-0","health":"external"}'
cargo run --locked -- --dry-run request test --profile game --gpus sim-0 --memory-mib 4096
```

The last command returns a pending request with reason `unsafe_device`. A ready observation can unblock it. No automatic timeout marks a device safe.

## Loopback API

`serve` binds only to IPv4 loopback. Its default mode exposes static assets, the simulation routes, `GET /healthz`, `GET /api/v1/demo` and stateless `POST /api/v1/onboarding/validate` for a policy draft. The handoff viewer always shows the bundled replay.

For a local single-operator session, set a random token of at least 32 printable ASCII characters without spaces. This enables the following routes on the selected simulator journal. The token grants full simulator access. Keep it out of command history and logs.

```sh
export GPUHARVEST_TOKEN="$(openssl rand -hex 32)"
cargo run --locked -- --db api.db serve
```

From a client with the same environment variable, send JSON with an Authorization header.

```sh
curl -H "Authorization: Bearer $GPUHARVEST_TOKEN" http://127.0.0.1:8787/api/v1/status
curl -H "Authorization: Bearer $GPUHARVEST_TOKEN" -H 'Content-Type: application/json' \
  -d '{"op":"pause","paused":true}' http://127.0.0.1:8787/api/v1/preview
```

| Route | Result |
| --- | --- |
| `GET /api/v1/status` | Current journal snapshot |
| `POST /api/v1/preview` | Proposed snapshot after one event |
| `POST /api/v1/events` | Commit one event and return the snapshot |

The [event enum](../crates/core/src/lib.rs) defines accepted payloads. The body limit is 8 KiB. Invalid credentials return 401. Domain conflicts return 409. The API is experimental and has no remote access, user roles or production activation flow.

## Mining lab

Open [Mining lab](http://127.0.0.1:8787/lab) from either viewer. All devices, profiles, fees and revenues in the [example file](../examples/mining.json) are fictional. Change the tariff or select a fault to recalculate. You can also run the comparison offline.

```sh
cargo run --locked -- compare
cargo run --locked -- compare examples/mining.json
```

The scenario describes a single 24-hour decision per device. Money fields use thousandths of a Thai baht (THB). For example, 4300 means 4.300 THB/kWh for the tariff. Each profile specifies gross revenue before fees, total fees in basis points, incremental wall power in watts and a one-time cost to enter that profile. Gross revenue is an input, not an inferred hashrate or live quote.

1. Subtract fees, 24 hours of incremental energy and any transition cost. Round expenses up to the nearest thousandth of a baht.
2. Return idle on pause, non-ready health, a quote age of at least 600 seconds or no positive net alternative.
3. Retain a profitable incumbent until at least 600 seconds have passed and the net gain exceeds both 5% and 1 THB. A losing incumbent gets no waiting period. Break otherwise equal choices by profile name.

The baseline selects Cobalt on `sim-0` and Amber on `sim-1`. A tariff of 10 THB/kWh leaves both idle. These are fixture outcomes. The lab never reads the live endpoint, writes the journal or launches a process.

`GET /api/v1/simulation/mining` returns the bundled input. POST a scenario to the same path for a stateless comparison. Invalid scenarios receive HTTP 422. The 8 KiB request limit also applies here.

For a time-based experiment with owner reservations, pause, restarts and an elapsed-time ledger, see the [automation dry run](dry-run.md).
