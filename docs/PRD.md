# Product requirements

Version 0.4, 2026-12-29.

- 0.1 described a general workbench for processes and memory. Most of that exists in
  [MemForge](https://github.com/deriana/memforge) already.
- 0.2 concentrated on what does not: the code behind a value.
- 0.3 adds a second question: what a running program is doing. The first one stays.
- 0.4 connects both in the window: from what a program does to the code that does it. The same is
  there for an AI, which can only read.

## Problem

**What is this program doing?** The Task Manager shows numbers for this moment, but not what
changed a minute ago, which libraries were loaded since then, or which files and servers are in
use. ForgeScope follows one program and writes down what happens.

**Which code changes this value?** A memory scanner answers where a value is. The next question
is usually who changes it, and that takes a debugger, a disassembler and some arithmetic to
connect the two. ForgeScope answers it with one command.

**How is this program made?** Between both is the step that beginners find hardest: from a program
that does something to the file and the function behind it. The window leads there with clicks,
and explains in plain words what is found on the way.

All of this in a code base that is small enough to learn from.

## Users

First of all the developer, to learn how processes, executables and debuggers work. Developers
who debug their own programs may find it useful too, which is an assumption.

## Principles

- **Read-only.** No command writes to another process or to the files it inspects.
- **Explicit.** The user chooses the process. Nothing is attached or elevated silently.
- **Honest.** Missing permissions, unsupported systems and uncertain results are reported as
  such, and only what is tested is called supported.
- **Local.** No account, no telemetry, no network access. That a program uses the network can be
  shown, but it is never sent anywhere. An AI that uses ForgeScope sends what it reads to its
  company, so the user has to set that up on purpose.
- **Light.** Following a program must not slow it down noticeably. It is not done by attaching a
  debugger, which only `watch` needs.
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
| PR-014 | Show function names from debug symbols | Should | Done, from PDB files |
| PR-015 | Inspect processes on Linux | Should | Planned |
| PR-016 | Follow the CPU time, memory, threads and handles of a process | Must | Done |
| PR-017 | Report libraries that are loaded or unloaded meanwhile | Must | Done |
| PR-018 | Follow a program that consists of several processes, such as a browser | Should | Done, for processes with the same name |
| PR-019 | Export what was followed in a versioned format | Should | Done |
| PR-020 | Report the files that a process opens | Should | Done, for files that stay open for a while |
| PR-021 | Report the network connections of a process | Should | Done, without the other side of UDP |
| PR-022 | Follow a program in a window, and record it | Could | Done |
| PR-023 | Report every file, however short it is open, with administrator rights | Could | Planned |
| PR-024 | Show who owns the address of the other side | Should | Done, for well-known companies |
| PR-025 | Show the open files and connections of a program as a map | Could | Done |
| PR-026 | Show what the files of a program are made of in the window | Should | Done |
| PR-027 | Tell in plain words what a program could do, with the functions that are the reason | Should | Done, for PE files |
| PR-028 | Follow calls through the machine code with clicks, with the names of imported functions | Should | Done, names for x86_64 |
| PR-029 | List the places that call a function or use an import | Should | Done, for x86 |
| PR-030 | Search the texts in a file, and show the code that uses one | Should | Done, for Latin letters |
| PR-031 | Give own names and notes to functions, saved in a file next to the recordings | Could | Done, for each build |
| PR-035 | Show a function as a map of who uses it and what it uses, and machine code only if asked for | Should | Done, up to 12 callers and 40 used things |
| PR-036 | Describe how a program is built in one file that an AI understands without anything else | Should | Done, with the most telling functions |
| PR-037 | Let an AI look at programs with the Model Context Protocol, only to read | Should | Done, tried with own requests and not with an AI yet |
| PR-038 | Show the steps of a function, with its decisions and loops | Should | Done, for x86, up to 300 steps |
| PR-039 | Stop a program at chosen code, and follow it instruction by instruction | Should | Done, up to three places, for 64-bit programs |
| PR-040 | Show the registers, the stack and the callers of a stopped program | Should | Done, only to look at |
| PR-032 | Compare two recordings, such as before and after an update | Could | Planned, stage 7 |
| PR-033 | Warn about chosen events, such as a connection to an unknown owner | Could | Planned, stage 7 |
| PR-034 | Find the code behind a value in the window, after asking and only for chosen programs | Could | Planned, stage 7 |

## Stages

1. **Follow the resources.** `forgescope monitor`, by asking Windows at a fixed interval. See
   [decision 0004](adr/0004-monitor-by-asking.md).
2. **Follow files and network.** Connections come from tables that every user can read. See
   [decision 0005](adr/0005-connections-from-the-tables-of-windows.md). Open files
   come from the handles of the program. See
   [decision 0006](adr/0006-open-files-from-handles.md).
3. **A window** for following a program. It uses the same crates as the command line. See
   [decision 0007](adr/0007-a-window-with-egui.md).
4. **Look inside.** The files of a program, what they could do, and their code, without touching
   the running program. See [decision 0009](adr/0009-look-inside-of-files-in-the-window.md).
5. **Find the way.** From an import or a text to the code that uses it, with own notes. See
   [decision 0010](adr/0010-search-uses-and-keep-notes.md). How it is shown is in
   [decision 0011](adr/0011-show-functions-as-a-map.md) and
   [decision 0013](adr/0013-show-the-steps-of-a-function.md).
6. **Stop and look.** The values at a certain place, while the program stands still. See
   [decision 0014](adr/0014-stop-with-the-registers-of-the-cpu.md).
7. **Compare and watch.** Differences between two runs, warnings, and `watch` in the window.

PR-001 to PR-013, PR-016, PR-017 and a tested build in CI make up the first alpha. The CI
passes on Windows. On Linux, one test expected a message of Windows, which is fixed but not
confirmed by another run yet.

## Not planned

- Writing memory, freezing values or patching files. MemForge covers the first two.
- Searching memory for values, which MemForge does too.
- Following the whole computer. The user chooses a program, as everywhere else.
- Recording the contents of files or network traffic, only that they are used and by whom.
- Changing registers, or code to stop at. Stops use the CPU and leave the memory as it is. See
  [decision 0014](adr/0014-stop-with-the-registers-of-the-cpu.md).
- Kernel drivers, a decompiler, an emulator, plugins or an AI assistant of its own. Others can look
  through ForgeScope. See [decision 0012](adr/0012-describe-programs-for-an-ai.md).
- Tools for an AI that attach a debugger, or that show or change memory.
- Bypassing anti-cheat software, copy protection or other access controls.

## Behavior that has to stay true

- A program is only stopped after the user agreed, and the window always shows how to let it go on.
- Every watchpoint and every stop is removed before detaching, also if the window is closed. See
  [decision 0002](adr/0002-hardware-watchpoints.md).
- An address, an RVA and a file offset are never shown without saying which one it is.
- Files are untrusted. A damaged one leads to an error, not to a panic.
- A path in a file cannot make ForgeScope contact another computer. See
  [decision 0003](adr/0003-function-names-from-pdb.md).
- Notes are never written into the program, and a file with notes that cannot be read is kept.
- What a program could do is always shown with the reason, and never as a verdict.
- An AI cannot make ForgeScope open a file on another computer, or change anything.
- Names from files and processes cannot send control characters to the terminal.
- An export of `watch` contains the watched values and the instructions, and one of `monitor`
  what is on the screen, but no other memory. It never replaces a file.

## Open questions

- Linux has no exception table with this exact layout. Can `.eh_frame` replace it?
- Event Tracing for Windows (ETW) only reports files to administrators. How is that explained to
  the user without raising privileges silently?
