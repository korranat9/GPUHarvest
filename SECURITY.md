# Security policy

The project is a development preview. Security fixes target the default branch. There are no supported production releases yet.

## Report privately

Use [GitHub private vulnerability reporting](https://github.com/korranat9/GPUHarvest/security/advisories/new). Include the revision, affected platform, minimal reproduction, expected boundary and observed impact. Use synthetic fixtures when possible. Keep exploit details and private data out of public issues.

## Operational boundaries

- Run as an unprivileged user. Keep the loopback viewer local. Do not expose it through a public proxy.
- The optional API uses one bearer credential for all simulation actions. Stop the server and change the token to rotate it. The browser viewer never needs the credential.
- Treat scenario files and SQLite journals as trusted local inputs. Use short fixtures. Resource consumption grows with history.
- The Linux monitor exposes aggregate GPU metrics to local clients. Its loopback Host and custom header checks do not authenticate local processes. Use only on trusted hosts. The monitor has no control routes and never serves raw process IDs or UUIDs.
- The Linux diagnostic invokes a fixed system utility and prints hardware identifiers. Redact output before sharing. It is unavailable through HTTP.
- The optional [CUDA trial](docs/cuda-trial.md) runs embedded diagnostic workers on two GPUs only with explicit CLI authorization. Use a trusted build environment and temporary directory. Sharing with resident clients can introduce contention. No trial controls are available over HTTP.
- The [diagnostic state directory](docs/adr/0005-trial-observation.md) must be private and on trusted local storage. Use the same user and state path for control and execution. The optional monitor panel exposes the latest typed trial summary to loopback clients.
- No component downloads or launches miners, accepts shell commands, changes clocks or power limits, or transfers funds.
