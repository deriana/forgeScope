# 0014: Stop a program with the debug registers of the CPU

Status: accepted, 2026-12-29

## Context

The files tell what a program could do, but not with which values. For that, it has to stand still
at a certain place, to show its registers and its stack. Until now, this was not planned, and
`watch` was the only thing that attached to a program. The user asked for it.

Debuggers usually write the instruction `int3` over the code. That changes the memory of the program,
which ForgeScope never does, and a program can notice it by looking at its own code.

## Decision

- **Stops use the debug registers**, like `watch`. See
  [decision 0002](0002-hardware-watchpoints.md). The CPU compares each position with an address, so no
  byte of the program changes. There are four of them for each thread. Three are for the user, and the
  last one is for "step over" and "step out".
- **One instruction** runs with the trap flag of the CPU. "Step over" and "step out" run until the
  same thread is at a certain address, and the stack is as high as before. So a function that calls
  itself does not stop too early.
- **Values cannot be changed.** ForgeScope writes only to the debug registers and to two flags that
  control stopping, and never to other registers or to the memory.
- **The window asks before it attaches**, and says what happens. The buttons are visible in all tabs
  from then on, because a program that stands still looks as if it had crashed.
- Closing the window waits until everything is removed. The program runs on.
- The window and `forgescope debug` describe a stop with the same crate, `forgescope-locate`.
- **An AI cannot do this.** Its tools still only read files and lists.

## Consequences

- At most three places at a time. Watching an address and stopping do not work at the same time,
  because Windows allows one debugger for each process.
- All threads stand still at a stop. During a step, the others run, so another one can get to a stop
  first. This is then shown instead.
- Values are known only while the program stands still. There is no button to pause it anywhere,
  because that would need a new thread in the program.
- If ForgeScope is ended by force, the program most likely crashes at the next stop.
- A program can notice the debugger, and anti-cheat software usually does.
- Only for 64-bit programs on x86_64 Windows.
