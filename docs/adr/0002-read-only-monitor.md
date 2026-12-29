# ADR 0002 · Separate live observations from simulated decisions

**Status** Accepted for Phase 1 monitoring

A low utilization reading can coexist with a protected GPU process. A stalled driver can also leave old data looking current. Observations therefore need an independent lifetime and must never grant a lease.

## Decision

Use a Linux-only NVML adapter behind an explicit `monitor` command. Run driver queries on one dedicated thread with a single latest-value channel. A blocked driver cannot block HTTP or cause overlapping sampler retries. Measure freshness using elapsed time since the start of each scan. Withhold samples at three seconds, on scan failure, on a closed channel or after inventory changes. Keep thermal state and up to 60 recent samples per UUID. Never serialize the UUID or process identifiers in the dashboard response.

Separate the monitor from the authenticated simulator writer. The monitor serves read-only metrics plus stateless fixture pages. The offline viewer cannot read telemetry. The mining comparison is a pure Rust function of user-supplied synthetic inputs. There is no transition from either the comparison or a live observation to execution.

## Consequences

A driver call that never returns requires an operator restart. Changing the installed devices also requires a fresh inventory. All samples and thermal state are in memory. Fresh readings do not establish ownership, full process visibility or permission to start work. Live job management requires separate design, consent and tests.
