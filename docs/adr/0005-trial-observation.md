# ADR 0005 · Keep CUDA supervision independent of the dashboard

**Status** Accepted for bounded Linux diagnostics

## Decision

The trial holds an exclusive advisory lock on a private per-user state directory across all stages. The lock covers different builds using the same directory. A second executable lock also covers the same binary across different state roots. CLI pause creates a directory marker and syncs the parent. Resume must acquire the state lock before removing the marker. This preserves a pause across supervisor restarts and prevents a quick resume from hiding it from the active owner.

Execution publishes a typed snapshot through a temporary file and atomic rename. The monitor can opt in to reading that file every second. It accepts bounded, owner-controlled reports with fixed fields. The HTTP layer has no launch, pause or resume routes. The snapshot carries no process handles, command strings or hardware identifiers. It never authorizes a grant.

A successful stage requires checked CUDA output, a complete power window, confirmed process exit and restored GPU baselines. Early termination can confirm device release without counting a stage. After supervisor loss, worker pipes close and any outstanding snapshot expires. The operator must verify actual release independently.

## Consequences

State is scoped to one user and local state directory. Changing accounts or paths creates another scope. Same-user processes with write access can alter the report. Directory locks and pause markers do not enforce host-wide isolation. The report is best effort during power loss. There is no automatic restart, consent to unattended work or execution from web requests.
