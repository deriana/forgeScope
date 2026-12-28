# 0007: A window with egui, only for following a program

Status: accepted, 2026-12-28

## Context

`forgescope monitor` needs a terminal and knowledge of its options. Following a program is
easier with a list to choose from and graphs. The options are:

- **Tauri**, as the first draft suggested. The window is a web page. It needs the browser
  engine WebView2, a second language and its tools, and data has to pass between both parts.
- **egui**, which is written in Rust and draws everything itself. The window of MemForge uses
  it too. The result is one file of 5 MB.
- **The controls of Windows.** They look most familiar, but have no graphs, and nothing could
  be used on Linux later.

## Decision

egui, in a program of its own called `forgescope-gui`.

- The command line stays small, as it does not contain the many packages for a window.
- What both have in common is in `forgescope-monitor`: following processes, describing events
  and saving them. So both report the same.
- The window follows programs and does not attach to them.
  [Decision 0009](0009-look-inside-of-files-in-the-window.md) adds a look at their files.
  `watch` attaches a debugger, which should not be one careless click away.
- A thread of its own follows the program. A slow answer from Windows does not stop the window.
- Files are only followed after a click, for the reason in
  [decision 0006](0006-open-files-from-handles.md).
- The graphs show the last five minutes, and the last 10,000 events are kept. A recording has no
  such limit. It has the format of `monitor --export` and always gets a new file in the documents
  folder, so that no dialog and no further package is needed.
- The map shows groups instead of single files and connections, as a browser has hundreds of them:
  the owners of addresses from [decision 0008](0008-owners-of-addresses-from-a-list.md), and
  folders by their purpose. A group stays after everything in it is closed, so that short
  connections are not overlooked.
- Programs have their own icon, which comes from their file. Companies only get their first letter,
  as their logos are not ours to use.
- What is followed cannot be changed while recording, because the file says it at its beginning.
- The tests find texts in what is drawn and click on them, without opening a window.

## Consequences

- There are many more dependencies, but only this program contains them.
- The tests do not show whether it looks good or whether a graphics driver has problems with
  it. This was only looked at on one computer.
- In one measurement, following and drawing together took about 50 ms of CPU time for each
  second while visible, and 20 ms while minimized.
- A recording grows until it is stopped, and the folder is not cleaned up.
