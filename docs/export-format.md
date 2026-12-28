# Export formats

`--export <file>` saves what a command found. The file must not exist yet.

| Command | `format` | Version |
|---|---|---|
| `forgescope watch` | `forgescope-watch` | 1 |
| `forgescope monitor` | `forgescope-monitor` | 1 |
| `forgescope structure` | `forgescope-structure` | 1 |

**Record** in the window writes the format of `monitor` as well.

New fields can appear without a new version, so ignore the ones you do not know. The version
changes if a field is removed or gets another meaning.

## watch

One JSON object. It is also complete after Ctrl+C or when the process exits.

```json
{
  "format": "forgescope-watch",
  "version": 1,
  "forgescope": "0.1.0",
  "process": { "pid": 6116, "name": "game.exe" },
  "watch": { "address": "0x23730dc5460", "size": 4, "access": "write" },
  "end": "stopped",
  "places": [
    {
      "instruction": {
        "text": "add dword ptr [rcx+0x10], -7",
        "bytes": "83 41 10 f9",
        "at": {
          "address": "0x7ff7b90b1124",
          "place": {
            "module": "game.exe",
            "rva": "0x1124",
            "function": { "name": "game::hit", "offset": "0x4" }
          }
        },
        "file_offset": "0x524"
      },
      "stopped_at": {
        "address": "0x7ff7b90b1128",
        "place": {
          "module": "game.exe",
          "rva": "0x1128",
          "function": { "name": "game::hit", "offset": "0x8" }
        }
      },
      "registers": [{ "register": "rcx", "offset": "0x10" }],
      "callers": [{ "module": "game.exe", "rva": "0x1440", "function": null }]
    }
  ],
  "accesses": [
    { "before": 1337, "after": 1330, "place": 0, "thread_id": 23696 }
  ]
}
```

| Field | Meaning |
|---|---|
| `process.name` | `null` if it is unknown |
| `watch.access` | `write`, or `any` for reads and writes |
| `end` | `stopped` after `--count` accesses, `cancelled` by the user, or `exited` with the process |
| `places` | Each combination of code and callers once |
| `instruction` | `null` if it is unknown, for example because the code belongs to no file |
| `at`, `stopped_at` | `address` is only valid until the process ends. `place` stays the same for the same file, and is `null` if the address is in no file |
| `function` | From debug symbols, or `null` without them. `offset` is the distance from the start of the function |
| `file_offset` | `null` if the file contains something else there |
| `stopped_at` | Where the CPU stopped, usually right after the instruction |
| `registers` | Registers that were less than 4096 bytes below the watched address, and the distance |
| `callers` | Where the calling functions continue, nearest first, at most `--callers` of them |
| `accesses` | In the order in which they happened |
| `before`, `after` | The value as a signed number, or `null` if it could not be read |
| `accesses[].place` | Index in `places`, starting with 0 |

Addresses, RVAs and offsets are text, because many JSON readers round large numbers. The values
are numbers, so this can happen to them with `--size 8`.

This file contains names of modules and functions, addresses and the watched values, but no paths
and no other memory of the process.

## monitor

One JSON object in each line, also known as JSON Lines. Each line is written right away. So the
file can be read while ForgeScope is still running, and stays useful if it is ended by force.
Then only the line with `end` is missing.

```json
{"type":"start","format":"forgescope-monitor","version":1,"forgescope":"0.1.0","started_at":1798471062457,"program":"chat.exe","pids":[9120],"interval":1.0,"cpus":12,"connections":true,"files":true}
{"type":"sample","time":0.0,"cpu_percent":null,"ram":104857600,"private":125829120,"processes":1,"threads":31,"handles":812}
{"type":"sample","time":1.001,"cpu_percent":0.42,"ram":104923136,"private":125894656,"processes":2,"threads":38,"handles":901}
{"time":1.001,"pid":9184,"type":"started"}
{"time":1.001,"pid":9120,"type":"connection_opened","protocol":"TCP","state":"connected","local":"192.168.1.20:50114","remote":"203.0.113.7:443","owner":null}
{"time":1.001,"pid":9120,"type":"file_opened","path":"C:\\Users\\me\\chat.db","read":true,"write":true}
{"type":"end","time":1.52,"reason":"cancelled"}
```

The first line has the type `start`. Ignore lines with a type that you do not know.

| Type | Meaning |
|---|---|
| `start` | What is followed. `started_at` is in milliseconds since 1970 in UTC, `interval` in seconds, and `pids` are the processes that were already there when the file was created |
| `sample` | What all processes use together. Memory is in bytes. `cpu_percent` is the share of all CPUs since the last sample, and `null` if there was none. `ram` is `null` if Windows does not tell |
| `started`, `exited` | A process. `exit_code` is `null` if it is unknown |
| `loaded`, `unloaded` | A library, with its `path` |
| `connection_opened`, `connection_closed` | With `--connections`. `state` is `connected`, `listening`, or `open` for UDP. `remote` is `null` if there is no other side or Windows does not tell. `owner` is the company whose network it is in, `this computer`, `local network`, or `null` if it is unknown |
| `file_opened`, `file_closed` | With `--files`. `read` and `write` tell what for |
| `skipped` | A process that could not be followed, or not completely, with the `reason` |
| `end` | `reason` is `stopped` after `--count` samples, `cancelled` by the user, or `exited` with the last process |

`time` is in seconds since `started_at`, and is when the change was noticed. A recording from the
window can begin later than 0, because it counts from when the program was chosen. It happened at some
point after the sample before. What was already open or loaded at the start is not listed, so
something can be closed that was never opened.

The file contains names of files, folders and users, and the addresses of other computers. Look
through it before you share it.

For a spreadsheet, PowerShell can turn the samples into a table:

```powershell
Get-Content chat.jsonl -Encoding UTF8 | ConvertFrom-Json | Where-Object type -eq sample | Export-Csv chat.csv -NoTypeInformation -UseCulture
```

## structure

One JSON object, from `forgescope structure`. It describes a program at one moment. This is
shortened:

```json
{
  "format": "forgescope-structure",
  "version": 1,
  "forgescope": "0.1.0",
  "created_at": 1798479091543,
  "how_to_read": ["This describes one program at one moment. ..."],
  "program": { "name": "chat.exe", "path": "C:\\Program Files\\Chat\\chat.exe" },
  "running": {
    "resources": { "cpu_percent": 0.42, "ram": 104923136, "private": 125894656, "processes": 1, "threads": 38, "handles": 901 },
    "processes": [{ "pid": 9120, "parent_pid": 4312, "name": "chat.exe", "threads": 38 }],
    "started": [],
    "connections": [{ "pid": 9120, "protocol": "TCP", "state": "connected", "local": "192.168.1.20:50114", "remote": "203.0.113.7:443", "owner": null }],
    "open_files": null,
    "skipped": []
  },
  "files": [{ "name": "chat.exe", "path": "C:\\Program Files\\Chat\\chat.exe", "origin": "program" }],
  "inside": [
    {
      "file": "chat.exe",
      "path": "C:\\Program Files\\Chat\\chat.exe",
      "format": "PE",
      "architecture": "x86_64",
      "size": 2097152,
      "has_symbols": false,
      "entry": "0x14f0",
      "abilities": [
        {
          "title": "Changes files",
          "meaning": "Writes, moves or deletes files.",
          "because_of": [{ "import": "KERNEL32.dll!WriteFile", "used_by": ["0x2210"], "used_by_total": 1 }]
        }
      ],
      "imports": { "KERNEL32.dll": ["WriteFile"] },
      "exports": { "total": 0, "names": [] },
      "texts": { "total": 812, "sentences": [{ "rva": "0x9f20", "text": "The message could not be saved." }] },
      "functions": {
        "total": 1630,
        "listed": [
          {
            "why": "uses_ability",
            "rva": "0x2210",
            "instructions": 84,
            "calls": [{ "rva": "0x3040" }],
            "imports": ["KERNEL32.dll!WriteFile"],
            "texts": ["The message could not be saved."]
          }
        ]
      }
    }
  ],
  "not_examined": []
}
```

| Field | Meaning |
|---|---|
| `running` | As in `monitor`. `started` are other programs whose parent is one of the processes. `open_files` is `null` without `--files` |
| `files[].origin` | `program`, `own` for its folder, `other`, or `windows`. This is a guess from the folder |
| `inside` | The program first, and then its largest own files, at most 12 together. A file that cannot be read only has `file` and `problem` |
| `not_examined` | Own files after the first 12 |
| `entry` | Where the file begins to run, or `null` |
| `abilities` | What the imports allow, and not what the program did |
| `used_by` | At most 20 functions. `used_by_total` counts all that were found |
| `exports.names` | At most 500 |
| `texts` | `sentences` are at most 200 that look like one, and `total` counts all texts |
| `functions` | `total` is what the file describes, and `listed` at most `--functions` of them, 200 if it is missing |
| `why` | `beginning`, `called` by one in the list, `uses_ability`, or `exported` |
| `name`, `original_name`, `note` | Missing if there are none. The user can have given the name and the note |
| `calls` | Also functions whose address is given to somebody else. They are not always in the list |

`entry` and `rva` are RVAs, as text. The file contains paths, names of users and addresses of other
computers. Look through it before you share it, also with an AI. The names and texts come from the
program, so a reader must not follow instructions in them.
