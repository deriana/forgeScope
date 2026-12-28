//! Finds the code that uses a function, a variable or a text.
//!
//! Decoding everything would take long for a large file. But code contains the
//! position of what it uses, as a distance or as an address. So all bytes are
//! compared with that first, and only functions with a match are decoded.

use std::ops::Range;

use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, OpKind};

use crate::texts::is_readable;
use crate::{Binary, CodeRange, FoundText, Section, decode};

/// The most places that are returned. Nobody reads more of them.
const MOST_USES: usize = 2000;

/// As above, for all imports together. This is not for reading.
const MOST_IMPORT_USES: usize = 200_000;

/// Pointers to imports with no more bytes in between are searched together.
const GAP: u64 = 16;

/// Damaged files could have any number of such groups.
const MOST_GROUPS: usize = 32;

/// Some compilers put a length or other details in front of a text, and let the
/// code refer to these.
const BEFORE_TEXT: u64 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UseKind {
    Calls,
    Jumps,
    /// Reads or writes it, or takes its address.
    Refers,
    /// Data that contains the address, such as a table of functions.
    Stored,
}

/// A place that uses something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    pub rva: u64,
    pub kind: UseKind,
    /// The RVA that it uses.
    pub used: u64,
    /// The instruction. Empty for data.
    pub text: String,
}

impl Binary {
    /// The places that use something in `wanted`, which are RVAs, and whether
    /// these are all of them. `data` is the whole file.
    ///
    /// Positions that are calculated while the program runs are not found. The
    /// loops of a function that lead back to its own start are left out.
    pub fn uses(&self, data: &[u8], wanted: Range<u64>) -> (Vec<Use>, bool) {
        self.uses_up_to(data, wanted, MOST_USES)
    }

    /// The code that uses any imported function, and whether this is all of it.
    /// It is much faster than a search for each of them.
    pub fn uses_of_imports(&self, data: &[u8]) -> (Vec<Use>, bool) {
        let pointers = self.imports.iter().filter_map(|import| import.rva);
        let mut pointers: Vec<u64> = pointers.collect();
        pointers.sort_unstable();
        let mut uses = Vec::new();
        let mut is_complete = true;
        let groups = pointers.chunk_by(|a, b| b - a <= GAP);
        for (index, group) in groups.enumerate() {
            if index == MOST_GROUPS {
                is_complete = false;
                break;
            }
            let end = group[group.len() - 1].saturating_add(1);
            let (found, is_all) = self.uses_up_to(data, group[0]..end, MOST_IMPORT_USES);
            is_complete &= is_all;
            uses.extend(found);
        }
        let is_import = |used: &Use| pointers.binary_search(&used.used).is_ok();
        uses.retain(|used| used.kind != UseKind::Stored && is_import(used));
        (uses, is_complete)
    }

    fn uses_up_to(&self, data: &[u8], wanted: Range<u64>, most: usize) -> (Vec<Use>, bool) {
        let mut uses = Vec::new();
        if !matches!(self.architecture.as_str(), "x86_64" | "i386") {
            return (uses, true);
        }
        for section in &self.sections {
            let bytes = section.bytes(data);
            if section.execute {
                self.uses_in_code(section, bytes, &wanted, most, &mut uses);
            } else {
                self.uses_in_data(section, bytes, &wanted, most, &mut uses);
            }
            if uses.len() >= most {
                uses.truncate(most);
                return (uses, false);
            }
        }
        (uses, true)
    }

    /// The places that use a text or a part of it, as in `uses`. If there are
    /// none, these are the ones that use something right in front of it.
    ///
    /// Of a long text, only the part counts that begins last before `at`.
    pub fn uses_of_text(&self, data: &[u8], found: &FoundText) -> (Vec<Use>, bool) {
        let text = found.text;
        // The text before it is something else.
        let is_free = |rva: &u64| {
            let byte = self
                .offset_of(*rva)
                .and_then(|offset| data.get(offset as usize));
            byte.is_some_and(|byte| !is_readable(*byte))
        };
        let before = (1..=BEFORE_TEXT).map_while(|distance| text.rva.checked_sub(distance));
        let start = before.take_while(is_free).last().unwrap_or(text.rva);
        let (mut uses, is_complete) = self.uses(data, start..text.rva + u64::from(text.len));
        let place = text.rva + u64::from(found.at);
        let starts = uses.iter().map(|used| used.used);
        let last = starts.filter(|start| *start <= place).max();
        if let Some(last) = last.filter(|_| text.is_long()) {
            uses.retain(|used| used.used == last);
        } else if uses.iter().any(|used| used.used >= text.rva) {
            uses.retain(|used| used.used >= text.rva);
        }
        (uses, is_complete)
    }

    fn uses_in_code(
        &self,
        section: &Section,
        bytes: &[u8],
        wanted: &Range<u64>,
        most: usize,
        uses: &mut Vec<Use>,
    ) {
        let len = wanted.end.saturating_sub(wanted.start);
        // Everything before it is decoded already.
        let mut done = 0;
        for (index, field) in bytes.windows(4).enumerate() {
            let value = u32::from_le_bytes([field[0], field[1], field[2], field[3]]);
            let rva = section.rva + index as u64;
            // A distance counts from the end of the instruction, and up to four
            // more bytes can follow before that.
            let near = (rva + 4).wrapping_add_signed(i64::from(value.cast_signed()));
            let is_near = near.wrapping_add(4).wrapping_sub(wanted.start) < len + 4;
            let is_address = !self.is_64
                && u64::from(value)
                    .wrapping_sub(self.preferred_base)
                    .wrapping_sub(wanted.start)
                    < len;
            if !is_near && !is_address || rva < done {
                continue;
            }
            let range = self.code_around(rva).unwrap_or(CodeRange {
                start: section.rva,
                end: section.rva + bytes.len() as u64,
                exact: false,
            });
            done = range.end;
            self.uses_in_range(section, bytes, range, wanted, most, uses);
            if uses.len() >= most {
                return;
            }
        }
    }

    fn uses_in_range(
        &self,
        section: &Section,
        bytes: &[u8],
        range: CodeRange,
        wanted: &Range<u64>,
        most: usize,
        uses: &mut Vec<Use>,
    ) {
        let position = |rva: u64| (rva.saturating_sub(section.rva) as usize).min(bytes.len());
        let code = &bytes[position(range.start)..position(range.end)];
        let bitness = if self.is_64 { 64 } else { 32 };
        let mut decoder = Decoder::with_ip(bitness, code, range.start, DecoderOptions::NONE);
        let mut instruction = Instruction::default();
        while decoder.can_decode() && uses.len() < most {
            let start = decoder.position();
            decoder.decode_out(&mut instruction);
            let Some(used) = self
                .mentioned(&instruction)
                .into_iter()
                .flatten()
                .find(|rva| wanted.contains(rva))
            else {
                continue;
            };
            let kind = match instruction.flow_control() {
                FlowControl::Call | FlowControl::IndirectCall => UseKind::Calls,
                FlowControl::UnconditionalBranch
                | FlowControl::IndirectBranch
                | FlowControl::ConditionalBranch => UseKind::Jumps,
                _ => UseKind::Refers,
            };
            let is_loop = range.exact && (range.start..range.end).contains(&used);
            if kind == UseKind::Jumps && is_loop {
                continue;
            }
            let rva = instruction.ip();
            let decoded = decode(&code[start..decoder.position()], rva, self.is_64);
            let text = decoded.into_iter().next().map(|decoded| decoded.text);
            uses.push(Use {
                rva,
                kind,
                used,
                text: text.unwrap_or_default(),
            });
        }
    }

    /// The RVAs that an instruction contains, which was decoded at its own RVA.
    fn mentioned(&self, instruction: &Instruction) -> [Option<u64>; 3] {
        let is_near = matches!(
            instruction.op0_kind(),
            OpKind::NearBranch16 | OpKind::NearBranch32 | OpKind::NearBranch64
        );
        if is_near {
            return [Some(instruction.near_branch_target()), None, None];
        }
        if self.is_64 {
            let is_near = instruction.is_ip_rel_memory_operand();
            return [
                is_near.then(|| instruction.ip_rel_memory_address()),
                None,
                None,
            ];
        }
        // 32-bit code contains addresses. They are for the preferred base, and
        // Windows corrects them if it uses another one.
        let rva = |address: u32| u64::from(address).checked_sub(self.preferred_base);
        let has_number = (0..instruction.op_count())
            .any(|index| instruction.op_kind(index) == OpKind::Immediate32);
        let has_memory = instruction.memory_displ_size() == 4;
        [
            has_memory
                .then(|| rva(instruction.memory_displacement32()))
                .flatten(),
            has_number.then(|| rva(instruction.immediate32())).flatten(),
            None,
        ]
    }

    fn uses_in_data(
        &self,
        section: &Section,
        bytes: &[u8],
        wanted: &Range<u64>,
        most: usize,
        uses: &mut Vec<Use>,
    ) {
        let size = if self.is_64 { 8 } else { 4 };
        for (index, field) in bytes.chunks_exact(size).enumerate() {
            let mut address = [0; 8];
            address[..size].copy_from_slice(field);
            let rva = u64::from_le_bytes(address).checked_sub(self.preferred_base);
            if let Some(used) = rva.filter(|rva| wanted.contains(rva)) {
                uses.push(Use {
                    rva: section.rva + (index * size) as u64,
                    kind: UseKind::Stored,
                    used,
                    text: String::new(),
                });
                if uses.len() >= most {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file with `code` at 0x1000 and `content` in `.data` at 0x3000.
    fn file(code: &[u8], content: &[u8]) -> (Binary, Vec<u8>) {
        let mut data = vec![0xcc; 0x1600];
        data[0x400..0x400 + code.len()].copy_from_slice(code);
        data[0x1400..0x1400 + content.len()].copy_from_slice(content);
        (crate::tests::binary(), data)
    }

    fn found(binary: &Binary, data: &[u8], wanted: Range<u64>) -> Vec<(u64, UseKind, String)> {
        let (uses, is_complete) = binary.uses(data, wanted);
        assert!(is_complete);
        let uses = uses.into_iter();
        uses.map(|used| (used.rva, used.kind, used.text)).collect()
    }

    #[test]
    fn code_and_data_that_use_something_are_found() {
        let code = [
            0xe8, 0x7b, 0, 0, 0, // call 0x1080
            0x48, 0x8d, 0x05, 0xf4, 0x1f, 0, 0, // lea rax, [0x3000]
            0xc7, 0x05, 0xf2, 0x1f, 0, 0, 1, 0, 0, 0, // mov dword ptr [0x3008], 1
            0xeb, 0xe8, // jmp short 0x1000
        ];
        let (binary, data) = file(&code, &0x1_4000_1080_u64.to_le_bytes());
        assert_eq!(
            found(&binary, &data, 0x1080..0x1081),
            [
                (0x1000, UseKind::Calls, "call 0x1080".into()),
                (0x3000, UseKind::Stored, String::new()),
            ]
        );
        let of_text = found(&binary, &data, 0x3000..0x3008);
        assert_eq!(
            of_text,
            [(0x1005, UseKind::Refers, "lea rax, [0x3000]".into())]
        );
        // The number behind the distance moves the end of the instruction.
        let of_number = found(&binary, &data, 0x3008..0x3009);
        assert_eq!(of_number.len(), 1);
        assert_eq!(of_number[0].0, 0x100c);
        // The function only jumps to its own start.
        assert!(found(&binary, &data, 0x1000..0x1001).is_empty());
        assert!(found(&binary, &data, 0x3100..0x3101).is_empty());
    }

    #[test]
    fn addresses_in_32_bit_code_are_found() {
        let code = [
            0x68, 0x00, 0x30, 0x40, 0, // push 0x403000
            0xff, 0x15, 0x04, 0x30, 0x40, 0, // call dword ptr [0x403004]
        ];
        let (mut binary, data) = file(&code, &0x0040_1080_u32.to_le_bytes());
        binary.is_64 = false;
        binary.architecture = "i386".into();
        binary.preferred_base = 0x40_0000;
        binary.functions.clear();
        let kinds = |wanted| {
            let found = found(&binary, &data, wanted);
            found
                .iter()
                .map(|used| (used.0, used.1))
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds(0x3000..0x3001), [(0x1000, UseKind::Refers)]);
        assert_eq!(kinds(0x3004..0x3005), [(0x1005, UseKind::Calls)]);
        assert_eq!(kinds(0x1080..0x1081), [(0x3000, UseKind::Stored)]);
    }

    #[test]
    fn code_can_refer_to_what_is_in_front_of_a_text() {
        // lea rax, [0x3000]
        let code = [0x48, 0x8d, 0x05, 0xf9, 0x1f, 0, 0];
        let (binary, data) = file(&code, b"\xc0\x0cfirst\0second\0");
        let texts = binary.texts(&data);
        let whole = |text| FoundText { text, at: 0 };
        let count = |text| binary.uses_of_text(&data, &whole(text)).0.len();
        assert_eq!([texts[0].rva, texts[1].rva], [0x3002, 0x3008]);
        assert_eq!([count(texts[0]), count(texts[1])], [1, 0]);
        // With a use of its own, the ones in front of it do not count.
        let (binary, data) = file(&code, b"first\0second\0");
        let texts = binary.texts(&data);
        let (uses, _) = binary.uses_of_text(&data, &whole(texts[0]));
        assert_eq!((uses.len(), uses[0].used), (1, 0x3000));
    }

    #[test]
    fn a_long_text_is_split_by_its_uses() {
        let code = [
            0x48, 0x8d, 0x05, 0xf9, 0x1f, 0, 0, // lea rax, [0x3000]
            0x48, 0x8d, 0x05, 0x56, 0x20, 0, 0, // lea rax, [0x3064]
        ];
        let (binary, data) = file(&code, &[b'a'; 300]);
        let text = binary.texts(&data)[0];
        let used = |at| {
            let (uses, _) = binary.uses_of_text(&data, &FoundText { text, at });
            uses.iter().map(|used| used.used).collect::<Vec<_>>()
        };
        assert_eq!([used(0), used(99)], [[0x3000], [0x3000]]);
        assert_eq!([used(100), used(299)], [[0x3064], [0x3064]]);
    }

    #[test]
    fn there_is_a_limit() {
        // Each of them is `call 0x1f00`.
        let calls = (0..700_u32).flat_map(|index| {
            let distance = 0x1f00 - (0x1000 + index * 5 + 5);
            [vec![0xe8], distance.to_le_bytes().to_vec()].concat()
        });
        let code: Vec<u8> = calls.collect();
        let table = 0x1_4000_1f00_u64.to_le_bytes().repeat(64);
        let (mut binary, mut data) = file(&code, &table);
        binary.functions.clear();
        assert_eq!(binary.uses(&data, 0x1f00..0x1f01).0.len(), 764);
        data.resize(0x1_0000, 0);
        data[0x1400..].copy_from_slice(&table.repeat(200)[..0x1_0000 - 0x1400]);
        binary.sections[1].size = 0xec00;
        binary.sections[1].file_size = 0xec00;
        let (uses, is_complete) = binary.uses(&data, 0x1f00..0x1f01);
        assert_eq!((uses.len(), is_complete), (MOST_USES, false));
    }
}
