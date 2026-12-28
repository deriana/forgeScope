# 0009: Look inside of files in the window, but do not attach there

Status: accepted, 2026-12-28

## Context

The window showed what a program does, but not what it is made of. For that, one had to know the
commands `modules`, `binary` and `code`, and connect their results by hand. This is the part of
ForgeScope that helps with reverse engineering, and it was hidden from most people.

[Decision 0007](0007-a-window-with-egui.md) keeps the window to following a program, because
`watch` attaches a debugger.

## Decision

The window gets a tab **Inside**. It reads the files of the program and its libraries from the
disk, and does not touch the running program for it.

- **What it could do** is told in plain words, always with the imported functions that are the
  reason. The rules are a table in `forgescope-binary`, and are the same for every program.
- **Code is decoded from the file**, not from memory. A click on a call leads to that function.
- Calls of other files get their names from the import table, which says where each pointer is.
  Imports that are only loaded when needed count as well.
- A thread of its own reads the files and keeps only the current one, as some have hundreds of MB.
- `watch` stays out of the window until there is a design for asking first.

## Consequences

- It also works for a program that has ended, and for ones that object to being looked at, as
  only files are read. The list of libraries still comes from the process.
- An imported function may never be used, and one that is looked up while running is missing. So
  the abilities are a hint. They must not be read as a verdict about malware.
- Programs that change or unpack their own code in memory look different there. The command `code`
  reads the memory.
- Without a PDB file, only exported and imported functions have names.
- Functions are only known for x86_64 PE files. For others, the code after a position is shown.
- Which places call a function was not known at first.
  [Decision 0010](0010-search-uses-and-keep-notes.md) adds that.
