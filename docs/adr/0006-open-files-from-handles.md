# 0006: Find open files by looking at handles

Status: accepted, 2026-12-28

## Context

`forgescope files` lists the files that a program has open, and `forgescope monitor --files`
reports the ones that are opened or closed. The options are:

- **Event Tracing for Windows.** The provider `Microsoft-Windows-Kernel-File` reports every
  file, however short it is open. In an experiment without administrator rights, starting a
  trace worked for a member of the group "Performance Log Users", but switching on this
  provider was refused with "access denied".
- **Look at the handles.** Windows lists the handles of a process, but only tells what one
  stands for to the process that has it. So it has to be copied first. This needs no
  administrator rights. In the experiment it took 17 ms for 435 files of a Chrome process.

## Decision

The handles. ForgeScope does not require administrator rights for anything else either.

- Copying needs the right `PROCESS_DUP_HANDLE`. It could be misused to change the other
  process, so only `Files` asks for it, and only when files are wanted.
- The copies have no access rights. They cannot read or change the file, and are closed at once.
- Asking for the name can block for as long as another operation on the same handle runs, such
  as waiting for changes in a directory. An experiment confirmed this. So a thread of its own
  asks, and after half a second the handle is given up and counted as not identified.
- The name is the one that was used to open the file. Any other form would have to be looked up
  on the disk or in the network.
- Directories are left out. Libraries are shown by `modules` instead, as Windows closes their
  files after loading them.

## Consequences

- A file that is opened and closed between two lines is missed. This is the normal case for
  small files such as settings, so `monitor --files` does not show everything that a program
  reads. Doing that needs ETW and administrator rights, which is PR-023.
- While a copy exists, the file counts as open. If the program closes it in this moment and
  opens it again for itself alone, that can fail. It is a matter of microseconds, but the first
  effect of `monitor` on a program that is not zero, and another reason to only do it if asked.
- For a handle that was given up, the thread and the copy stay until ForgeScope ends.
- `--files` more than doubles the CPU time of `monitor`, from about 25 to 60 ms for each line
  with the 26 processes of Chrome.
