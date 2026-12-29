# Roadmap

This is a development preview. Each stage needs its own tests and review before hardware support is advertised.

| Stage | Focus | Exit evidence |
| --- | --- | --- |
| Foundation · current | Exclusive leases, simulated owner reclaim, SQLite, replay, CLI and local viewer | Portable tests, property checks, stale event rejection and reproducible crash scenarios |
| Linux observation · next | Read-only NVIDIA provider and external process detection | Compare UUIDs and samples with independent diagnostics. Missing or stale observations block background eligibility. |
| Opt-in automation | Explicit approvals, process supervision, thermal limits, measured costs and background job selection | Validate stop, restart, opt-out and loss of telemetry on approved hardware. Publish methods and limitations. |
| Owner integrations | Inference, media and gaming lifecycle, Windows pilot | Exercise cancellation, simultaneous clients and measured handoff latency. |
| Energy and extensions | Tariffs, solar and battery policies, versioned adapters | Replay failure cases before enabling decisions from external inputs. |

## Current limits

Simulation uses exclusive leases and manual time. The viewer shows a fixed scenario. The standalone Linux diagnostic samples once and cannot establish availability. The project has no live scheduler, process controller, profitability estimates, power controls, desktop installer or multi-host service.
