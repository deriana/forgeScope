# 0003: Read function names from local PDB files

Status: accepted, 2026-12-28

## Context

`game.exe+0x1124` is exact, but it does not say what the code is for. Compilers for Windows
can write the names of functions to a PDB file. There were three ways to read it:

1. `dbghelp`, a part of Windows. It understands everything, but it can download symbols if the
   computer is configured for that, and it only exists on Windows.
2. The library `pdb`. Its last release is from 2022.
3. The library `pdb2`, a continuation of `pdb` with releases in 2026.

## Decision

The third. It is written in Rust, works on every system and never uses the network by itself.

- The PDB file is looked for next to the program first, and then where the program says it was
  linked.
- That second path comes from an untrusted file. Only paths on a drive are followed.
  `\\server\share\game.pdb` would contact another computer, and is ignored.
- The id and age in both files have to match. Names from another build would be wrong
  without anyone noticing.
- Only the parts for the code in question are read, because PDB files can be several
  gigabytes large.
- One read never returns more than the size of the file. A damaged file could otherwise ask
  for any amount of memory.

## Consequences

- Most libraries of Windows stay without names, because their PDB files are not on the computer.
- A drive letter can belong to a network drive that the user has connected. This is not
  detected.
- Code that was inlined is shown under the function that contains it.
- Linkers can merge functions with identical code. The name can then be the one of the other
  function.
- Functions that use no stack are missing in the exception table, but symbols describe them.
  `code` shows exactly the function then, and not the gap between two others.
- The library checks its input, but it is not ours. Tests damage a real PDB file in many
  places to notice a panic.
- Names from DWARF, which ELF files and some compilers for Windows use, are not supported.
