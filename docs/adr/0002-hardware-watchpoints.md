# 0002: Watch addresses with the debug registers

Status: accepted, 2026-12-28

## Context

To find the code that changes a value, something has to notice the access at the moment it
happens. The options on Windows are:

- **Polling** the value. It shows that a value changed, but not who did it.
- **Guard pages.** They work for any number of bytes, but every access to the page stops the
  program, and the protection of its memory has to be changed.
- **Debug registers.** The CPU compares each access with up to four addresses by itself.

## Decision

ForgeScope uses one debug register and attaches with the debugging functions of Windows. The
memory and the code of the program stay as they are, and it runs at full speed between two
accesses.

The registers belong to a thread, so they are set for all threads, and for new ones when
Windows reports them.

## Details that are easy to get wrong

- The CPU stops *after* the instruction. Instructions have different lengths, so the previous
  one cannot be found by going back. The function is decoded from its start instead, which
  the exception table of the file provides.
- A `rep` instruction can stop before it is finished. It is then the current instruction, and
  not the previous one.
- Before detaching, the registers of all threads are cleared, and events that were already on
  their way are answered. Otherwise the next access raises an exception that nobody handles,
  and the program ends. This is tied to `Drop`, so it also happens after a panic.
- Values on the stack that look like return addresses are often left over from earlier calls.
  Callers are therefore found with the unwind information, not by searching.
- Windows writes the real base address into the header in memory. The preferred one has to be
  read from the file.

## Consequences

- Only 1, 2, 4 or 8 aligned bytes can be watched.
- The CPU cannot report reads alone, only reads together with writes.
- It does not work while another debugger is attached.
- If ForgeScope is ended by force, the watchpoint stays behind and the program most likely
  crashes at the next access. Nothing can prevent this from outside.
