# Product requirements

Version 0.2, 2026-12-28. This replaces the draft 0.1, which described a general workbench
for processes and memory. Most of that exists in
[MemForge](https://github.com/deriana/memforge) already, so ForgeScope concentrates on what
does not: the code behind a value.

## Problem

A memory scanner answers where a value is. The next question is usually who changes it, and
that takes a debugger, a disassembler and some arithmetic to connect the two. ForgeScope
answers it with one command, in a code base that is small enough to learn from.

## Users

First of all the developer, to learn how processes, executables and debuggers work. Developers
who debug their own programs may find it useful too, which is an assumption.

## Principles

- **Read-only.** No command writes to another process or to the files it inspects.
- **Explicit.** The user chooses the process. Nothing is attached or elevated silently.
- **Honest.** Missing permissions, unsupported systems and uncertain results are reported as
  such, and only what is tested is called supported.
- **Local.** No account, no telemetry, no network access.
- **Small steps.** Something that works from beginning to end comes before breadth.

## Requirements

"Done" means implemented and covered by tests on Windows x86_64.

| ID | Requirement | Priority | Status |
|---|---|---|---|
| PR-001 | List processes with pid, name and architecture | Must | Done |
| PR-002 | List the modules of a process | Must | Done |
| PR-003 | List memory regions with their access rights | Must | Done |
| PR-004 | Read a bounded range of memory, and say if only a part could be read | Must | Done |
| PR-005 | Tell apart: no permission, no such process, exited, unreadable, unsupported | Must | Done |
| PR-006 | Report the instruction that writes to an address | Must | Done |
| PR-007 | Report reads as well, if asked for | Should | Done |
| PR-008 | Show the callers of that instruction | Should | Done |
| PR-009 | Give the position in the module and in the file, clearly labeled | Must | Done |
| PR-010 | Show the machine code around a position | Must | Done |
| PR-011 | Inspect sections, imports and exports of PE and ELF files | Must | Done |
| PR-012 | Leave the process working normally after watching it, also after an error | Must | Done |
| PR-013 | Export the findings in a versioned format | Must | Done |
| PR-014 | Show function names from debug symbols | Should | Planned |
| PR-015 | Inspect processes on Linux | Should | Planned |

PR-001 to PR-013 and a tested build in CI make up the first alpha. CI has not run yet.

## Not planned

- Writing memory, freezing values or patching files. MemForge covers the first two.
- Searching memory for values, which MemForge does too.
- A complete debugger with breakpoints in code, stepping or changing registers. Watching an
  address is the only thing that ForgeScope attaches for.
- Kernel drivers, a decompiler, an emulator, plugins or an AI assistant.
- Bypassing anti-cheat software, copy protection or other access controls.

## Behavior that has to stay true

- Every watchpoint is removed before detaching. See
  [decision 0002](adr/0002-hardware-watchpoints.md).
- An address, an RVA and a file offset are never shown without saying which one it is.
- Files are untrusted. A damaged one leads to an error, not to a panic.
- Names from files and processes cannot send control characters to the terminal.
- An export contains the watched values and the instructions, but no other memory. It never
  replaces a file.

## Open questions

- Do function names come from `dbghelp` on Windows or from a library that reads PDB files on
  every system? `dbghelp` can access the network if it is configured to, which would break
  the principle above.
- Linux has no exception table with this exact layout. Can `.eh_frame` replace it?
- Is a window worth the effort, or is the command line enough?
