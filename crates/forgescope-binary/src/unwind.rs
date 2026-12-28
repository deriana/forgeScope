//! Finds the caller of a function on x86_64 Windows.
//!
//! The file describes what the start of each function does to the stack. Undoing
//! that leads to the return address. The format is documented under "x64
//! exception handling" by Microsoft.

use crate::Binary;

const RSP: usize = 4;

/// Real functions have at most a few parts. This stops at damaged files.
const MAX_CHAIN: usize = 32;

/// A thread inside of a function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub rip: u64,
    /// By their number in machine code: rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi
    /// and then r8 to r15.
    pub registers: [u64; 16],
}

impl Frame {
    fn pop(&mut self, read: &mut dyn FnMut(u64) -> Option<u64>) -> Option<u64> {
        let value = read(self.registers[RSP])?;
        self.registers[RSP] = self.registers[RSP].checked_add(8)?;
        Some(value)
    }
}

impl Binary {
    /// The state after the function around `frame` has returned.
    ///
    /// `data` is the file, `base` where it is loaded, and `read` returns eight
    /// bytes from the memory of the process. The result is `None` if the file
    /// does not describe its functions or something does not make sense.
    ///
    /// It is wrong if the function is in the middle of returning, when it has
    /// already undone a part itself.
    pub fn caller(
        &self,
        data: &[u8],
        base: u64,
        frame: &Frame,
        read: &mut dyn FnMut(u64) -> Option<u64>,
    ) -> Option<Frame> {
        if self.functions.is_empty() {
            return None;
        }
        let mut frame = frame.clone();
        let rva = frame.rip.checked_sub(base)?;
        // A return address can be right behind the function, if the call was
        // the last thing in it.
        let function = self
            .function_at(rva)
            .or_else(|| self.function_at(rva.checked_sub(1)?));
        if let Some(function) = function {
            let mut progress = rva - function.start;
            let mut unwind = function.unwind;
            for part in 0.. {
                if part == MAX_CHAIN {
                    return None;
                }
                if unwind & 1 != 0 {
                    // It refers to the entry of another function.
                    unwind = u64::from(self.u32_at(data, (unwind & !1) + 8)?);
                }
                match self.undo(data, unwind, progress, &mut frame, read)? {
                    Next::Return => break,
                    Next::Interrupted => return Some(frame),
                    Next::Part(next) => {
                        unwind = next;
                        progress = u64::MAX;
                    }
                }
            }
        }
        // A function without a description leaves the stack alone.
        frame.rip = frame.pop(read)?;
        Some(frame)
    }

    /// Undoes what the function did in its first `progress` bytes.
    fn undo(
        &self,
        data: &[u8],
        unwind: u64,
        progress: u64,
        frame: &mut Frame,
        read: &mut dyn FnMut(u64) -> Option<u64>,
    ) -> Option<Next> {
        let [flags, prologue, count, frame_register] = self.bytes_at(data, unwind)?;
        if !matches!(flags & 7, 1 | 2) {
            return None;
        }
        let codes: Vec<[u8; 2]> = (0..u64::from(count))
            .map(|index| self.bytes_at(data, unwind + 4 + index * 2))
            .collect::<Option<_>>()?;
        let slot = |index: usize| codes.get(index).map(|code| u16::from_le_bytes(*code));
        let wide = |index: usize| Some(u64::from(slot(index)?) | u64::from(slot(index + 1)?) << 16);

        let pointer = usize::from(frame_register & 15);
        let pointer_base = |frame: &Frame| {
            frame.registers[pointer].checked_sub(u64::from(frame_register >> 4) * 16)
        };
        // Saved registers are relative to the stack after the prologue. Later
        // changes to the stack pointer only happen with a frame pointer.
        let is_set = progress >= u64::from(prologue)
            || codes
                .iter()
                .any(|[at, code]| code & 15 == 3 && u64::from(*at) <= progress);
        let saved = if pointer != 0 && is_set {
            pointer_base(frame)?
        } else {
            frame.registers[RSP]
        };

        let mut index = 0;
        while index < codes.len() {
            let [at, code] = codes[index];
            let (operation, info) = (code & 15, usize::from(code >> 4));
            let extra = match (operation, info) {
                (1, 0) | (4 | 8, _) => 1,
                (1, 1) | (5 | 9, _) => 2,
                _ => 0,
            };
            if u64::from(at) <= progress {
                match operation {
                    0 => frame.registers[info] = frame.pop(read)?,
                    1 => {
                        let size = match info {
                            0 => u64::from(slot(index + 1)?) * 8,
                            1 => wide(index + 1)?,
                            _ => return None,
                        };
                        frame.registers[RSP] = frame.registers[RSP].checked_add(size)?;
                    }
                    2 => {
                        let size = info as u64 * 8 + 8;
                        frame.registers[RSP] = frame.registers[RSP].checked_add(size)?;
                    }
                    3 => frame.registers[RSP] = pointer_base(frame)?,
                    4 => {
                        let offset = u64::from(slot(index + 1)?) * 8;
                        frame.registers[info] = read(saved.checked_add(offset)?)?;
                    }
                    5 => {
                        let offset = wide(index + 1)?;
                        frame.registers[info] = read(saved.checked_add(offset)?)?;
                    }
                    // Where the function returns, and saved vector registers.
                    6 | 8 | 9 => {}
                    10 => {
                        // The CPU itself interrupted the thread here.
                        let top = frame.registers[RSP].checked_add(info as u64 * 8)?;
                        frame.rip = read(top)?;
                        frame.registers[RSP] = read(top.checked_add(24)?)?;
                        return Some(Next::Interrupted);
                    }
                    _ => return None,
                }
            }
            index += 1 + extra;
        }

        if flags >> 3 & 4 == 0 {
            return Some(Next::Return);
        }
        // The description continues with the one of another part. There is
        // always an even number of codes in front of it.
        let next = unwind + 4 + u64::from(count).next_multiple_of(2) * 2;
        Some(Next::Part(u64::from(self.u32_at(data, next + 8)?)))
    }

    fn bytes_at<const N: usize>(&self, data: &[u8], rva: u64) -> Option<[u8; N]> {
        let offset = usize::try_from(self.offset_of(rva)?).ok()?;
        data.get(offset..)?.first_chunk().copied()
    }

    fn u32_at(&self, data: &[u8], rva: u64) -> Option<u32> {
        self.bytes_at(data, rva).map(u32::from_le_bytes)
    }
}

enum Next {
    /// The return address is on top of the stack.
    Return,
    /// The frame is complete already.
    Interrupted,
    /// RVA of another description to go on with.
    Part(u64),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Function, Section};

    const BASE: u64 = 0x7ff6_0000_0000;
    const STACK: u64 = 0x10_0000;

    /// A file that has one function from 0x1000 to 0x1100 and `info` at 0x2000.
    fn unwind(info: &[u8], progress: u64, registers: [u64; 16], stack: &[u64]) -> Option<Frame> {
        let section = |name: &str, rva, offset| Section {
            name: name.into(),
            rva,
            size: 0x1000,
            offset,
            file_size: 0x1000,
            read: true,
            write: false,
            execute: rva == 0x1000,
        };
        let binary = Binary {
            format: "PE",
            architecture: "x86_64".into(),
            is_64: true,
            preferred_base: 0,
            entry: 0,
            sections: vec![
                section(".text", 0x1000, 0),
                section(".rdata", 0x2000, 0x1000),
            ],
            imports: Vec::new(),
            exports: Vec::new(),
            functions: vec![Function {
                start: 0x1000,
                end: 0x1100,
                unwind: 0x2000,
            }],
            pdb: None,
        };
        let mut data = vec![0; 0x2000];
        data[0x1000..0x1000 + info.len()].copy_from_slice(info);
        let frame = Frame {
            rip: BASE + 0x1000 + progress,
            registers,
        };
        binary.caller(&data, BASE, &frame, &mut |address| {
            let index = address.checked_sub(STACK)? / 8;
            stack.get(index as usize).copied()
        })
    }

    fn registers(rsp: u64) -> [u64; 16] {
        let mut registers = [0; 16];
        registers[RSP] = rsp;
        registers
    }

    /// push rbx; sub rsp, 0x20
    const SIMPLE: [u8; 8] = [1, 5, 2, 0, 5, 0x32, 1, 0x30];

    #[test]
    fn the_prologue_is_undone() {
        let stack = [0, 0, 0, 0, 0xb, 0xaaaa];
        let caller = unwind(&SIMPLE, 0x50, registers(STACK), &stack).unwrap();
        assert_eq!(caller.rip, 0xaaaa);
        assert_eq!(caller.registers[3], 0xb, "rbx");
        assert_eq!(caller.registers[RSP], STACK + 48);
    }

    #[test]
    fn only_finished_steps_of_the_prologue_are_undone() {
        let caller = |progress, stack: &[u64]| {
            let frame = unwind(&SIMPLE, progress, registers(STACK), stack).unwrap();
            (frame.rip, frame.registers[RSP] - STACK)
        };
        assert_eq!(caller(0, &[0xaaaa]), (0xaaaa, 8));
        assert_eq!(caller(1, &[0xb, 0xaaaa]), (0xaaaa, 16));
        assert_eq!(caller(4, &[0xb, 0xaaaa]), (0xaaaa, 16));
        assert_eq!(caller(5, &[0, 0, 0, 0, 0xb, 0xaaaa]), (0xaaaa, 48));
    }

    #[test]
    fn a_frame_pointer_overrides_the_stack_pointer() {
        // push rbp; sub rsp, 0x20; lea rbp, [rsp+0x10]
        let info = [1, 10, 3, 0x15, 10, 0x03, 5, 0x32, 1, 0x50];
        let mut state = registers(STACK - 0x400);
        state[5] = STACK + 0x10;
        let stack = [0, 0, 0, 0, 0xb, 0xaaaa];
        let caller = unwind(&info, 0x50, state, &stack).unwrap();
        assert_eq!((caller.rip, caller.registers[5]), (0xaaaa, 0xb));
    }

    #[test]
    fn a_function_without_description_only_has_a_return_address() {
        let caller = unwind(&SIMPLE, 0x200, registers(STACK), &[0xaaaa]).unwrap();
        assert_eq!((caller.rip, caller.registers[RSP]), (0xaaaa, STACK + 8));
    }

    #[test]
    fn damaged_descriptions_end_the_search() {
        // It continues with itself forever.
        let endless = [0x21, 0, 0, 0, 0, 0x10, 0, 0, 0, 0x11, 0, 0, 0, 0x20, 0, 0];
        assert_eq!(unwind(&endless, 0x50, registers(STACK), &[0xaaaa]), None);
        for first in 0..=u8::MAX {
            for code in 0..=u8::MAX {
                let info = [first, 0, 3, 0xff, 0, code, 0xff, 0xff, 0xff, 0xff];
                let _ = unwind(&info, 0x50, [u64::MAX - 4; 16], &[0xaaaa]);
                let _ = unwind(&info, 0x50, registers(STACK), &[0xaaaa]);
            }
        }
    }
}
