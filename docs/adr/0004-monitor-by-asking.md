# 0004: Follow a program by asking Windows at an interval

Status: accepted, 2026-12-28

## Context

`forgescope monitor` shows what a program uses and which libraries it loads. The options are:

- **Attach a debugger.** Windows then reports each library and thread at once. But the program
  stops for every event, can notice it, and only one debugger can be attached.
- **Event Tracing for Windows.** It reports events without stopping the program, but following
  other processes usually requires administrator rights.
- **Ask at an interval.** It needs no more rights than the other commands and leaves the
  program alone.

## Decision

The third for stage 1. Stage 2 needs events for files and connections, and gets a decision of
its own.

- CPU time is a share of all CPUs, so 100% is the whole computer.
- RAM is the working set. It includes libraries that other processes share, so the RAM of
  several processes cannot be added up. `PRIVATE` can.
- Libraries are compared by base address and path with the ones from the line before.

## Consequences

- What starts and ends between two lines is missed. A shorter `--interval` makes this less
  likely, but never impossible.
- Nothing has to be cleaned up. Ending ForgeScope by force is harmless here, unlike with
  `watch`.
- Each line reads the list of all processes, because only that has the number of threads.
