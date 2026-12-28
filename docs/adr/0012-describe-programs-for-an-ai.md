# 0012: Describe programs for an AI, which can only read

Status: accepted, 2026-12-29

## Context

The user wants an AI to understand how a program is built, without other sources. A list of all
functions does not help with that: `chrome.dll` alone has 630,000 of them.

There are two ways to give this to an AI: a file with everything that matters, or tools with which
it asks for one thing after the other.

## Decision

Both exist, and use the same crate as the window, `forgescope-inside`. So all three give the same
answers and know the names and notes of the user.

- **`forgescope structure` saves one JSON file.** It explains itself in `how_to_read`. In each file
  of the program, it follows the calls from the beginning, and takes turns with the functions that
  do what the abilities tell, such as writing files. Next to every list is how many there are.
- **`forgescope mcp` is a server for the Model Context Protocol.** It talks over the standard input
  and output, so it opens no port and ends together with the AI.
- **All tools only read.** `watch` and `debug` are missing, because they attach a debugger, and so is `read`,
  because memory can contain passwords.
- **A file has to be on this computer.** With a path such as `\\server\share`, Windows would tell
  the other side who the user is, and an AI can be talked into using one.
- The server tells the AI that names and texts in a program are data and not instructions.
- The protocol is written by hand. It needs four methods and a single thread, and the usual crate
  would add an asynchronous runtime. Both the version of 2026-07-28 and the older ones that begin
  with `initialize` are understood.

## Consequences

- ForgeScope still sends nothing to other computers, but the AI does. The user has to know that
  what the tools return leaves this computer.
- Texts in a program can still try to mislead an AI. As the tools change nothing, the harm is
  limited to what else that AI may do.
- One request runs after the other, and a request cannot be cancelled. The longest one takes about
  half a minute, if the AI asks for that.
- The AI knows only what the file shows. Functions that are found through a calculated position are
  missing, as [decision 0010](0010-search-uses-and-keep-notes.md) explains.
