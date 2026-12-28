# 0001: A project of its own, next to MemForge

Status: accepted, 2026-12-28

## Context

The first draft of the requirements described listing processes, reading memory and scanning
for values. MemForge does all of this already. What it lacks is everything about code:
executable files, machine code and finding out what accesses an address.

There were three ways to add that:

1. Add it to MemForge.
2. Start a new project that depends on the crates of MemForge.
3. Start a new project with its own small process layer.

## Decision

The third. ForgeScope is written in Rust, and its process layer follows the design of
MemForge without depending on it.

- MemForge finds and changes values. ForgeScope never changes anything. As separate programs,
  this can be promised and checked: ForgeScope never asks Windows for the right to write.
- The process layer is a few hundred lines, because it leaves out scanning, writing and
  everything that supports them.
- One purpose of the project is to understand these mechanisms by building them.

## Consequences

- A mistake in the shared design has to be fixed in both projects.
- MemForge can change its interfaces without breaking ForgeScope.
- Users who need both functions install two programs.
- If the two layers stay the same for a long time, a shared crate can be reconsidered.
