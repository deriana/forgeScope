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

The third for stage 1. Stage 2 gets decisions of its own, such as
[0005](0005-connections-from-the-tables-of-windows.md) for connections and
[0006](0006-open-files-from-handles.md) for files.

- CPU time is a share of all CPUs, so 100% is the whole computer.
- RAM is the private working set. The normal one includes libraries that other processes share,
  and would count them once for each process of a browser.
- A name stands for all processes that have it, including new ones. Following the children
  instead would add programs that were only started from there, such as from a terminal.
- Libraries come from the list that the loader of the program keeps. Searching the memory, as
  `modules` does, found the same ones in Chrome, Discord and the Explorer, but took about
  230 ms instead of 1 ms for the 28 processes of Chrome.

## Consequences

- What starts and ends between two lines is missed. A shorter `--interval` makes this less
  likely, but never impossible.
- Nothing has to be cleaned up. Ending ForgeScope by force is harmless here, unlike with
  `watch`.
- A library that replaces another one at the same address between two lines is not noticed.
- Each line reads the list of all processes once, because only that has the number of threads
  and the new processes.
- Versions of Windows that do not know the private working set show `-` for the RAM. This is
  not tested.
