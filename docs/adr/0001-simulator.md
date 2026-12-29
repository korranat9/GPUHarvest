# ADR 0001 · One planner for simulation and replay

**Status** Accepted for the prototype

## Context

An inference request may need multiple devices. A scheduler that grants one GPU early, treats expiry as proof of release or trusts a delayed callback can overcommit a device. We need a way to reproduce these races without launching real workloads.

## Decision

Keep one Rust workspace with two crates. Both forbid unsafe code.

```text
CLI / local HTTP → bounded Tokio queue → SQLite transaction → pure planner
Scenario JSON ──────────────────────────────────────────────→ pure planner
Linux inspect → one read-only nvidia-smi query → terminal
```

The core proposes a new snapshot for each event. A hardware provider seeds inventory. A workload observer confirms a specific draining generation. In simulation an explicit verification event supplies that confirmation. A live observer would have to verify actual handles, device assignment and quiescence independently.

The planner checks each requested device before admitting a group. It sorts pending work by descending priority, earliest deadline, request time and stable ID. A waiting group blocks overlapping lower-ranked requests. Only background leases can be selected for reclaim. A blocked group cannot drain a background job while another member is protected.

Granted, draining and verifying leases hold their entire group. Renewals and lifecycle transitions receive the new journal revision as a generation. A release request starts a drain. Expiry and restart move occupied devices into verification. Only a matching confirmation can free them. A new grant also requires a ready observation on every device.

## Consequences

The Tokio task serializes messages within a process. SQLite takes a write reservation before replay and append, so separate CLI processes also serialize. A transaction commits before the caller receives a result. The journal stores accepted events and configuration changes. Failed requests and dry runs leave no records. Replaying the full history costs more as the journal grows. Use short scenarios until snapshots, journal version migration and retention policies are implemented.

The embedded viewer uses HTML, CSS and JavaScript to keep a single Cargo build. The UI renders frames produced by Rust. It has no scheduling logic or control token. A larger dashboard and desktop companion can later consume the same local contracts.

Live execution requires a separate review. Durable owner consent, independently verified workload identity, recovery after reboot, background supervision and safe failure on missing telemetry must precede unattended operation. A low utilization reading alone cannot authorize work.
