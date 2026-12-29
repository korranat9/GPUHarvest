# ADR 0004 · Supervise a bounded two-GPU CUDA trial

**Status** Accepted for Phase 1 diagnostics

## Context

The replay planner needs evidence that a higher-priority group can wait for real CUDA contexts to exit. A resident process can be idle and still own memory. The scheduler has no authority over that process.

## Decision

An optional Linux CLI command creates two private trial slots from measured free memory. Grants are exclusive within the trial. Existing host clients remain outside its control. Only an explicit command may launch the compiled diagnostics. The monitor, scenario files, simulator journal and HTTP APIs have no execution path to them.

The planner assigns one slot per background job. A paired request enters the priority queue while both are active. Each worker receives a single UUID through its environment. The parent checks the child's compute context on the assigned card and checks both sets of resident clients before allowing either kernel to run.

Closing the control pipes starts a cooperative drain. Both children must exit successfully with positive verification counts. The parent checks process sets and memory on both cards before confirming the draining generations. Failure abandons the private session. Error cleanup holds direct child handles and never signals a process discovered through NVML.

## Consequences

The command embeds a native CUDA executable built from reviewed source. Default binaries remain portable. The worker checks for a closed pipe between batches and has an eight-second loop deadline. A blocked driver call can outlive this deadline. The parent polls driver state and cannot prevent contention between samples.

The CLI retains no durable grants and cannot accept user commands. A service, automatic recovery, workload migration and arbitrary applications require separate design and review.
