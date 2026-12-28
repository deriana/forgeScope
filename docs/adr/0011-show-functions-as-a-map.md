# 0011: Show functions as a map, and machine code only if asked for

Status: accepted, 2026-12-29

## Context

The tab **Inside** showed everything at once: some 200 files in one list, a card for each ability,
all sections, and machine code as the first view of a function. The user found it too complex.
Most of the files belong to Windows and say little about the program.

## Decision

- **Files are grouped by who they belong to**, judging by their folder. The program comes first, and
  the files of Windows are folded. A search looks in all groups.
- **The first page is short.** Each ability is a small button that shows its reason after a click.
  Below are three ways to go on. Sizes and sections are folded.
- **A function is a map**: who uses it, the function, and what it uses. Machine code is a second
  view of the same function.
- One side shows at most 12 callers or 40 used things. The last box leads to the rest.
- Without a search, only texts that look like sentences are listed.
- A search with a single result leads directly to that code.

## Consequences

- The map does not show the order of the calls, or under which condition they happen. Its
  steps tell that. See [decision 0013](0013-show-the-steps-of-a-function.md).
- The folder is a guess. A driver in the folder of Windows counts as a file of Windows.
- Where the file does not say how long a function is, it ends at the first instruction that nothing
  leads behind. This can be too early if a jump uses a table.
