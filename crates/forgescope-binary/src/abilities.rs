//! Tells in plain words what a program could do, from the functions of Windows
//! that it imports.
//!
//! This is a hint and not a proof. A program may never call what it imports, and
//! it can look up other functions while it runs. Most of this is normal: a
//! browser does nearly everything in here.

use crate::Binary;

/// Something that a program could do, and the reason to think so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ability {
    pub title: &'static str,
    pub meaning: &'static str,
    /// The imported functions that belong to it, sorted.
    pub functions: Vec<String>,
}

struct Rule {
    title: &'static str,
    meaning: &'static str,
    /// Everything from these libraries counts, without `.dll`.
    libraries: &'static [&'static str],
    /// Without the `A` or `W` at the end, which only tells the kind of text.
    functions: &'static [&'static str],
}

const RULES: &[Rule] = &[
    Rule {
        title: "Uses the network",
        meaning: "Connects to servers, or lets others connect.",
        libraries: &[
            "ws2_32", "wsock32", "winhttp", "wininet", "dnsapi", "urlmon",
        ],
        functions: &[],
    },
    Rule {
        title: "Changes files",
        meaning: "Writes, moves or deletes files.",
        libraries: &[],
        functions: &[
            "CopyFile",
            "CopyFileEx",
            "DeleteFile",
            "MoveFile",
            "MoveFileEx",
            "NtWriteFile",
            "RemoveDirectory",
            "ReplaceFile",
            "SHFileOperation",
            "WriteFile",
            "WriteFileEx",
        ],
    },
    Rule {
        title: "Changes the registry",
        meaning: "Saves settings where Windows keeps its own.",
        libraries: &[],
        functions: &[
            "RegCreateKey",
            "RegCreateKeyEx",
            "RegDeleteKey",
            "RegDeleteKeyEx",
            "RegDeleteTree",
            "RegDeleteValue",
            "RegSetKeyValue",
            "RegSetValue",
            "RegSetValueEx",
            "SHSetValue",
        ],
    },
    Rule {
        title: "Starts programs",
        meaning: "Runs other programs or opens files with them.",
        libraries: &[],
        functions: &[
            "CreateProcess",
            "CreateProcessAsUser",
            "CreateProcessWithLogon",
            "CreateProcessWithToken",
            "ShellExecute",
            "ShellExecuteEx",
            "WinExec",
        ],
    },
    Rule {
        title: "Looks at other programs",
        meaning: "Lists what is running, or reads its memory.",
        libraries: &[],
        functions: &[
            "CreateToolhelp32Snapshot",
            "EnumProcessModules",
            "EnumProcesses",
            "K32EnumProcessModules",
            "K32EnumProcesses",
            "NtQuerySystemInformation",
            "OpenProcess",
            "ReadProcessMemory",
        ],
    },
    Rule {
        title: "Changes other programs",
        meaning: "Writes to their memory or runs code in them. Debuggers do this, and cheats and malware too.",
        libraries: &[],
        functions: &[
            "CreateRemoteThread",
            "CreateRemoteThreadEx",
            "NtMapViewOfSection",
            "NtWriteVirtualMemory",
            "QueueUserAPC",
            "SetThreadContext",
            "VirtualAllocEx",
            "VirtualProtectEx",
            "WriteProcessMemory",
        ],
    },
    Rule {
        title: "Notices keys and the mouse",
        meaning: "Also while another window is in use, if it wants to. Shortcuts and games need this.",
        libraries: &[],
        functions: &[
            "GetAsyncKeyState",
            "GetRawInputData",
            "RegisterHotKey",
            "RegisterRawInputDevices",
            "SetWindowsHookEx",
        ],
    },
    Rule {
        title: "Presses keys itself",
        meaning: "Acts as if somebody used the keyboard or the mouse.",
        libraries: &[],
        functions: &["SendInput", "keybd_event", "mouse_event"],
    },
    Rule {
        title: "Uses the clipboard",
        meaning: "Reads or replaces what was copied.",
        libraries: &[],
        functions: &["GetClipboardData", "OpenClipboard", "SetClipboardData"],
    },
    Rule {
        title: "Encrypts or checks data",
        meaning: "Protects data, or checks signatures and certificates.",
        libraries: &[
            "bcrypt",
            "bcryptprimitives",
            "crypt32",
            "ncrypt",
            "wintrust",
        ],
        functions: &[
            "CryptDecrypt",
            "CryptEncrypt",
            "CryptGenRandom",
            "CryptHashData",
        ],
    },
    Rule {
        title: "Draws with the graphics card",
        meaning: "Shows 3D or fast graphics.",
        libraries: &[
            "d2d1", "d3d9", "d3d10", "d3d11", "d3d12", "dcomp", "dxgi", "opengl32", "vulkan-1",
        ],
        functions: &[],
    },
    Rule {
        title: "Uses sound",
        meaning: "Plays or records sound.",
        libraries: &["dsound", "mmdevapi", "xaudio2_8", "xaudio2_9"],
        functions: &["PlaySound", "waveInOpen", "waveOutOpen"],
    },
    Rule {
        title: "Loads more code later",
        meaning: "Looks up libraries and functions while it runs, so this list can be incomplete.",
        libraries: &[],
        functions: &["GetProcAddress", "LoadLibrary", "LoadLibraryEx"],
    },
    Rule {
        title: "Asks for more rights",
        meaning: "Changes what it may do, or works with services of Windows.",
        libraries: &[],
        functions: &[
            "AdjustTokenPrivileges",
            "ControlService",
            "CreateService",
            "OpenSCManager",
            "StartService",
        ],
    },
    Rule {
        title: "Checks for a debugger",
        meaning: "Often only a part of the C++ runtime, but also a protection against analysis.",
        libraries: &[],
        functions: &[
            "CheckRemoteDebuggerPresent",
            "IsDebuggerPresent",
            "NtQueryInformationProcess",
            "NtSetInformationThread",
        ],
    },
];

impl Rule {
    fn fits(&self, library: &str, function: &str) -> bool {
        let library = library.to_ascii_lowercase();
        let library = library.strip_suffix(".dll").unwrap_or(&library);
        let general = function.strip_suffix(['A', 'W']).unwrap_or(function);
        self.libraries.contains(&library)
            || self.functions.contains(&function)
            || self.functions.contains(&general)
    }
}

impl Binary {
    /// What the program could do. Always empty for ELF files.
    pub fn abilities(&self) -> Vec<Ability> {
        let abilities = RULES.iter().map(|rule| {
            let imports = self.imports.iter();
            let mut functions: Vec<String> = imports
                .filter(|import| rule.fits(&import.library, &import.name))
                .map(|import| match import.name.strip_prefix('#') {
                    // Only a number says nothing without the library.
                    Some(_) => format!("{} {}", import.library, import.name),
                    None => import.name.clone(),
                })
                .collect();
            functions.sort();
            functions.dedup();
            Ability {
                title: rule.title,
                meaning: rule.meaning,
                functions,
            }
        });
        abilities.filter(|a| !a.functions.is_empty()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Symbol;

    fn abilities(imports: &[(&str, &str)]) -> Vec<Ability> {
        let mut binary = crate::tests::binary();
        let symbols = imports.iter().map(|(library, name)| Symbol {
            name: (*name).into(),
            library: (*library).into(),
            rva: None,
        });
        binary.imports = symbols.collect();
        binary.abilities()
    }

    #[test]
    fn functions_become_abilities() {
        let found = abilities(&[
            ("KERNEL32.dll", "WriteFile"),
            ("KERNEL32.dll", "DeleteFileW"),
            ("KERNEL32.dll", "ReadFile"),
            ("WS2_32.dll", "#115"),
        ]);
        let titles: Vec<&str> = found.iter().map(|a| a.title).collect();
        assert_eq!(titles, ["Uses the network", "Changes files"]);
        assert_eq!(found[0].functions, ["WS2_32.dll #115"]);
        assert_eq!(found[1].functions, ["DeleteFileW", "WriteFile"]);
    }

    #[test]
    fn similar_names_do_not_count() {
        assert!(abilities(&[("KERNEL32.dll", "WriteFileGather")]).is_empty());
        assert!(abilities(&[("KERNEL32.dll", "ReadFile")]).is_empty());
        assert!(abilities(&[]).is_empty());
    }
}
