# ForgeScope

**See what a program is doing, and find the code behind a value.**

ForgeScope follows a running program: its CPU time, its memory and the libraries it loads. And
if you know where a value is, it tells you which instruction changes it, which functions led
there, and where that instruction is in the file on disk.
It only reads: it never writes to the memory of another process.

> [!NOTE]
> **Early development.** There is no release yet, and only Windows on x86_64 can inspect
> processes. See [what works where](#platforms).

## See it work

### In a window

`forgescope-gui` shows a list of the running programs. Choose one to see its CPU and RAM over
time, and below that:

- **Map**: the program in the middle, with lines to the companies whose servers it talks to and
  to the folders whose files it has open. Click on one of them for the details.
- **Inside**: the files of the program, with those of Windows kept apart. **Start** tells in plain
  words what a file could do. Click on that to see why. **Explore** shows one function as a map,
  with who uses it on the left and what it uses on the right. Every box leads further. **Flow**
  shows the steps of that function from top to bottom, where it decides and what repeats, and the
  machine code is one click away. Search a message under **Texts** to find the code that uses it.
  Own names and notes are saved in `Documents\ForgeScope`. This never changes the files.
- **Stop here** in Explore lets the program stand still when it gets to that code. Then you see its
  registers and stack, and can go on step by step. It asks first, as the program does not react
  meanwhile.
- **Events**: the processes, libraries, connections and files that come and go, one after the
  other.

Files are only followed after a click on **Files**. With a name, as in
`forgescope-gui chat.exe`, it starts right away. Everything else needs the command line.

**Record** saves everything from then on in a new file in `Documents\ForgeScope`, in the same
[format](docs/export-format.md) as `monitor --export`.

### What is it doing?

```console
> forgescope monitor chrome.exe
Monitoring chrome.exe, 32 processes. Ctrl+C stops.

     TIME     CPU          RAM      PRIVATE PROCESSES  THREADS  HANDLES
    0.0 s       -   2813.6 MiB   5673.5 MiB        32      762    17669
    ...
    4.0 s    5.3%   2816.2 MiB   5675.9 MiB        32      762    16966
    5.0 s    7.3%   2724.5 MiB   5654.0 MiB        31      737    16919
          exited   process 29804 with code 0
```

It also reports processes that start, and libraries that are loaded or unloaded. 100% CPU is
the whole computer. RAM is what no other program shares, as in the Task Manager, and PRIVATE
also counts what was swapped out.

### Who is it talking to?

```console
> forgescope connections chat.exe
    PID  PROTOCOL STATE       LOCAL               REMOTE
   9120  TCP      connected   192.168.1.20:50114  203.0.113.7:443 (Example)
   9120  TCP      listening   127.0.0.1:6463      -
   9184  UDP      open        0.0.0.0:57810       -
```

`forgescope monitor chat.exe --connections` reports the ones that open or close meanwhile.
The addresses and the owner in this example are made up.

### Which files does it use?

```console
> forgescope files chat.exe
    PID  ACCESS     FILE
   9120  read       C:\Program Files\Chat\resources.pak
   9120  read+write C:\Users\me\AppData\Local\Chat\history.db
```

`forgescope monitor chat.exe --files` reports the ones that are opened or closed meanwhile.

### Who changes this value?

A game stores the health of the player at `0x1a6940a5430`. Who changes it?

```console
> forgescope watch game.exe 0x1a6940a5430 --count 2
Watching 4 bytes at 0x1a6940a5430 in process 20516. The value is 1337.
Use the program now. Ctrl+C stops watching.

#1  1337 -> 1330
    code     add dword ptr [rcx+0x10], -7
    at       game.exe+0x1124 (game::hit)
    in file  offset 0x524: 83 41 10 f9
    address  rcx+0x10
    callers  game.exe+0x1440 (game::fight)
             game.exe+0x1006 (game::main)
    thread   5872

#2  1330 -> 1323  by the same code as #1

Stopped watching after 2 accesses from 1 places.
```

`game.exe+0x1124` stays the same each time the program runs, so it also works tomorrow:

```console
> forgescope code game.exe game.exe+0x1124 --context 1
Function game::hit of game.exe, 12 instructions

  +0x1120     48 83 ec 38                    sub rsp, 0x38
> +0x1124     83 41 10 f9                    add dword ptr [rcx+0x10], -7
  +0x1128     48 83 c1 14                    add rcx, 0x14
```

### Which values does it have there?

```console
> forgescope debug game.exe game.exe+0x1124
```

The program stands still each time it gets there, and ForgeScope shows the next instructions, the
registers, the stack and the callers. `s` runs one instruction, `o` does not go into calls, `u` runs
until the function is done, `c` continues, and `q` detaches. Up to three addresses are possible.

### Let an AI understand a program

```console
> forgescope structure chat.exe --export chat.json
```

This saves in one file what the program does right now and how it is built: its processes and
connections, what its files could do, and the most telling functions with their calls and texts.
The file explains itself, so an AI can read it without knowing ForgeScope. See the
[format](docs/export-format.md#structure).

With the Model Context Protocol (MCP), an AI can ask on its own, step by step. For Claude Code:

```sh
claude mcp add forgescope -- C:\path\to\forgescope.exe mcp
```

Other clients need the same command with the argument `mcp`. The tools only read. They cannot
attach a debugger, change anything or show the memory of another process. What they return goes
to the company behind the AI, and can contain names of users, files and servers.

## Commands
| Command | What it does |
|---|---|
| `forgescope ps [filter]` | List processes |
| `forgescope monitor <program>` | Follow CPU, memory, threads and libraries |
| `forgescope connections <program>` | List network connections |
| `forgescope files <program>` | List open files |
| `forgescope modules <process>` | List loaded programs and libraries |
| `forgescope regions <process> [--at <address>]` | List memory regions |
| `forgescope read <process> <address> [length]` | Show bytes in memory |
| `forgescope watch <process> <address>` | Find the code that changes an address |
| `forgescope debug <process> <address>...` | Stop at code, and show registers and stack |
| `forgescope code <process> <address>` | Show the machine code around an address |
| `forgescope binary <file>` | Inspect a PE or ELF file |
| `forgescope structure <program> --export <file>` | Describe how a program is built, for an AI |
| `forgescope mcp` | Let an AI look at programs |

A process is a pid or an exact name. For `monitor`, `connections`, `files` and `structure`, a name
stands for all processes that have it. An address is `0x1f0010` or `game.exe+0x18a4`.
`monitor --interval 0.5` asks more often than once a second, and `--count 10` stops after ten
lines. `watch --access any` also reports reads, and `--size` watches 1, 2, 4 or 8 bytes.
`watch` and `monitor` save their results for other programs with `--export <file>`, in
[documented formats](docs/export-format.md).

ForgeScope does not search for values. To find the address in the first place, use
[MemForge](https://github.com/deriana/memforge) or a similar tool.

## Build

You need [Rust](https://rustup.rs) 1.88 or newer.

```sh
cargo build --release     # target/release/forgescope and forgescope-gui
cargo test --workspace
```

## Platforms

| | Windows x86_64 | Other systems |
|---|---|---|
| Inspect PE and ELF files | Tested | Expected to work, not tested yet |
| Processes, regions, memory | Tested | Not yet |
| Monitor a program, its connections and files | Tested | Not yet |
| Window | Tested without opening it, and looked at on one computer | Not yet |
| Watch an address, stop at code | Tested, for 64-bit programs | Not yet |

Tested means that the tests pass on Windows 11 build 26300.

## Good to know

- **Monitoring can be ended at any time** without harm to the program. What starts and ends
  between two lines is missed.
- **Files that are only open for a moment are mostly missed,** such as settings that are read
  once. Seeing all of them would need administrator rights.
- **A program can use processes with other names,** for example for a built-in browser.
  `monitor` does not add them. `forgescope ps` shows the parent of each process.
- **Connections show the owner of the address,** such as Amazon, if it is a well-known company.
  Others can rent servers there, so it is often not the one behind the service. The name of the
  server is not shown. See [decision 0008](docs/adr/0008-owners-of-addresses-from-a-list.md).
  For UDP, Windows does not tell the other side. Browsers use UDP for many websites.
- **Games with anti-cheat can object** to any program that looks at them, even if it changes
  nothing. Do not use `watch`, `debug`, **Stop here** or `files` on them, and avoid the rest if
  your account matters.
- **Watching and stopping attach a debugger.** Windows allows one debugger per process. Programs can
  notice it, and some refuse to run then.
- **Do not kill ForgeScope while it is attached.** Ctrl+C or closing the window removes everything
  first. If ForgeScope is ended by force, the program most likely crashes at the next access or
  stop.
- **Callers can be missing.** The list ends where code belongs to no file, as with code that
  is generated at run time. If a function is about to return, its callers can be wrong.
- **Names need the PDB file** of the program, next to it or where it was built. Without one,
  functions only have positions. `forgescope binary <file>` shows whether it was found.
- **Names are of whole functions.** Code that the compiler inlined belongs to the function
  around it, and functions with identical code can share one name.

## Boundaries

Use ForgeScope only on programs that you own or have permission to examine. It does not
change other programs, raise its own privileges or hide itself, and it does not work around
anti-cheat software, copy protection or other access controls.

## Related projects

The process and memory layer follows the design of
[MemForge](https://github.com/deriana/memforge), my scanner and editor for process memory.
MemForge finds and changes values. ForgeScope shows what a program does, and where the changes
come from.

## Documentation

- [Product requirements](docs/PRD.md): what it is for, and what comes next
- [Export formats](docs/export-format.md): the files of `watch`, `monitor` and `structure`
- [Decision records](docs/adr): why it is built this way

## License

[MIT](LICENSE)
