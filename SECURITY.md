# Security policy

The project is a development preview. Security fixes target the default branch. There are no supported production releases yet.

## Report privately

Use [GitHub private vulnerability reporting](https://github.com/korranat9/GPUHarvest/security/advisories/new). Include the revision, affected platform, minimal reproduction, expected boundary and observed impact. Use synthetic fixtures when possible. Keep exploit details and private data out of public issues.

## Operational boundaries

- Run as an unprivileged user. Keep the loopback viewer local. Do not expose it through a public proxy.
- The optional API uses one bearer credential for all simulation actions. Stop the server and change the token to rotate it. The browser viewer never needs the credential.
- Treat scenario files and SQLite journals as trusted local inputs. Use short fixtures. Resource consumption grows with history.
- Keep the shadow ledger and its SQLite and lock files in a private local directory. The loopback shadow API exposes simulation reports and history to local clients. Local clients can change simulated tariffs, operating hours and GPU policies. Keep this service on a trusted machine and do not forward it publicly. Never share a ledger across unrelated monitors.
- Point `shadow` only at a trusted loopback GPUHarvest monitor or SSH tunnel. A local peer can falsify observations and decisions. Reports are matched by device index and cannot authenticate a physical GPU. The scheduler has no executor.
- The Linux monitor exposes aggregate GPU metrics to local clients. Its loopback Host and custom header checks do not authenticate local processes. Use only on trusted hosts. The monitor has no control routes and never serves raw process IDs or UUIDs.
- The Linux diagnostic invokes a fixed system utility and prints hardware identifiers. Redact output before sharing. It is unavailable through HTTP.
- The optional [CUDA trial](docs/cuda-trial.md) runs embedded diagnostic workers on two GPUs only with explicit CLI authorization. Use a trusted build environment and temporary directory. Sharing with resident clients can introduce contention. No trial controls are available over HTTP.
- The [diagnostic state directory](docs/adr/0005-trial-observation.md) must be private and on trusted local storage. Use the same user and state path for control and execution. The optional monitor panel exposes the latest typed trial summary to loopback clients.
- The [offline miner benchmark](docs/adr/0006-miner-bench.md) requires a separate build feature, an exact executable digest and an explicit CLI flag. It runs proprietary code with GPU access. Use only on an authorized host. The project distributes no miner.
- Enable public market requests only on trusted networks. The local Rigel adapter is read-only and its API may contain sensitive data. Never expose it publicly or share raw recordings. Preloaded benchmark reports are readable by other local clients.
- The optional [live trial](docs/live-trial.md) runs a pinned third-party miner with the host network and one GPU. It needs a separate build feature and explicit CLI execution. The worker can make outbound connections. Wallet addresses may appear in process arguments. Never pass a private key or seed phrase.
- Account checks send the public receiving address to 2Miners. Enabling them on shadow exposes filtered pool counters and history to local clients. The ledger stores a deterministic address digest for grouping records. Treat this as sensitive, linkable data.
- GPUHarvest does not accept shell commands, adjust clocks or power limits, or initiate transfers.
