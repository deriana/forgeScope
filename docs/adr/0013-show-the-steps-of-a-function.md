# 0013: Show the steps of a function from top to bottom

Status: accepted, 2026-12-29

## Context

The map of a function tells what it uses, but not in which order or under which condition. Only the
machine code did, and reading that takes practice. See
[decision 0011](0011-show-functions-as-a-map.md).

## Decision

- **A step is code that always runs from its first to its last instruction.** A jump ends one, and
  the target of a jump begins one. This is the usual control-flow graph.
- **Boxes say in words what a step does**: its calls and texts. A step without either only
  calculates. All instructions are one click away.
- **A comparison and the jump after it become one condition**, such as `eax == 0`. If something in
  between changes the result, only that is said which is certain.
- **An arrow is an answer**: green for yes, red for no, orange if it repeats something.
- **Tables of jumps are followed** if they hold distances from their own start, as compilers for
  x86_64 write them.
- Steps that nothing visible leads to come last. They handle errors, or are reached through a
  position that is calculated.
- An AI gets the same steps, in the same words, with `steps` of `show_function`.
- The layout is written by hand: rows by the longest way from the beginning, then a few rounds that
  move connected boxes closer. The usual programs for this would have to be installed separately.

## Consequences

- At most 300 steps are drawn, those closest to the beginning. An AI gets 100.
- The graph shows what can happen, not what did happen.
- A condition names registers, not variables. What `eax` means has to be found out from the call
  before it.
- Other kinds of tables, such as those with a second table of small numbers, end in "a calculated
  position", and their cases count as steps that nothing visible leads to.
- Compilers can split a function into several pieces, each with an entry of its own in the file.
  ForgeScope shows each piece alone, so an arrow into another piece becomes "goes on in". This also
  counts for the map.
- A call that never comes back looks like any other call, so a way can be drawn that never happens.
