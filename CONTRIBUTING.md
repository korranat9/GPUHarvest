# Contributing to GPUHarvest

Start with the [simulator guide](docs/usage.md). A minimal JSON sequence that reproduces an incorrect grant, a misleading decision reason or a restart bug makes a useful first contribution.

## Development

Install [rustup](https://rustup.rs/) and a native C build toolchain. Run these checks from the workspace root.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo run --locked -- doctor
```

Use synthetic IDs and deterministic time. Ordinary tests must work offline after dependencies have been fetched. Never require a GPU, wallet, elevated privileges or a live workload for CI.

## Pull requests

1. Branch from `main`. Describe the behavior you want to change and add a focused regression test.
2. Keep scheduling logic in `gpuharvest-core` and I/O in the application. Explain changes to safety boundaries in an architecture decision record.
3. Include before and after snapshots for planner changes or desktop and mobile screenshots for UI changes. Redact hostnames, hardware UUIDs and credentials.
4. Keep code, docs, commits and discussion in English. Be respectful and focus feedback on the work.

Report security issues [privately](SECURITY.md). Contributions are accepted under the project's Apache-2.0 license.
