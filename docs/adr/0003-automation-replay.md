# ADR 0003 · Replay owner events and market decisions together

**Status** Accepted for simulation

The profile comparison estimates one day of operation. The lease planner handles ownership, expiry and fencing. Neither alone explains how an interruption changes realized runtime in a simulated session.

## Decision

Use a bounded action log as the source of truth. The CLI and HTTP handler replay it against the same synthetic inventory. All grants, releases and confirmations pass through the lease planner. Only the replay controller can request a synthetic background lease. The controller checks pending owner intent as well as current occupancy before requesting a start.

Time advances in segments separated by policy boundaries. At each boundary the controller accounts for the preceding interval, advances leases, checks quote freshness and selects profiles. Only granted jobs accrue revenue. A stop request leaves power costs in place until the simulated observer acknowledges it. No accounting interval uses a price supplied later.

## Consequences

The replay endpoint is stateless and needs no control token. Histories and estimated balances are reproducible with the same fixture and software revision. Browser actions remain in tab storage and can be exported. Replays have no authority to verify real processes. Durable supervision, live market inputs and payout accounting remain separate work.
