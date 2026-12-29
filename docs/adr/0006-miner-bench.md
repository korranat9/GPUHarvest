# ADR 0006 · Isolate miner measurements from market observations

**Status** Experimental for supervised Linux diagnostics

## Decision

Use separate boundaries for public rates, existing miner telemetry and offline execution. Network clients have fixed destinations, response limits, timeouts and disabled redirects. Market requests send no wallet, benchmark or host inventory. Rigel requests stay on loopback. Public server routes never accept miner arguments or executable paths.

The optional Linux CLI pins a single lolMiner executable by SHA-256. It stages verified bytes in a private directory and invokes Bubblewrap directly with fixed arguments. A private network namespace has no host interfaces. The sandbox exposes read-only system libraries and hardware information, temporary storage, a private process namespace, NVIDIA control nodes and one selected GPU node. The worker sees no home directory, pool settings, wallet, shell scripts or host service sockets. Watchdog scripts and clock reset are disabled. Benchmark mode uses no pool.

The supervisor holds the CUDA diagnostic lock. It checks original compute and graphics clients, matches new compute activity to its sandbox process tree, and stops only its direct child. Bubblewrap ties sandbox lifetime to the supervisor. A separate deadline thread can stop the sandbox if telemetry stalls. Successful results require the original client sets and free memory after exit.

## Consequences

Bubblewrap and digest pinning do not eliminate driver risk. The miner shares a kernel and physical GPU with the host. Existing applications can change behavior between observations, and resident clients can compete for resources. A stalled kernel call can delay cleanup. Prefer a dedicated GPU. The benchmark is an explicit short experiment with no restart, pool, persistent installation or online mining path.

The normal Debian build includes quote display and read-only Rigel measurement. It excludes external miner execution. CI uses only fixtures and tests with no external downloads at runtime.
