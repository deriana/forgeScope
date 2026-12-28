# Export format

`forgescope watch <process> <address> --export <file>` saves its findings as JSON. The file
must not exist yet. It is also complete after Ctrl+C or when the process exits.

This describes version 1. New fields can appear without a new version, so ignore the ones you
do not know. The version changes if a field is removed or gets another meaning.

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

The file contains names of modules and functions, addresses and the watched values, but no paths
and no other memory of the process.
