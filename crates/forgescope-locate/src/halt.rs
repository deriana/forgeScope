//! What is known about a thread that was stopped.

use std::fmt;

use forgescope_binary::{Flow, Instruction};
use forgescope_debug::{Cause, Hit, Next};
use forgescope_monitor::clean;
use forgescope_process::{Error, Module, Process, Result};

use crate::{Code, Hex, Locator, Place};

/// How many values of the stack are read.
const SLOTS: u64 = 64;

/// How many of them the command line shows.
const SHOWN_SLOTS: usize = 8;

const MOST_CALLERS: usize = 32;

/// The longest text that is shown for a pointer, in bytes.
const MOST_TEXT: usize = 80;

/// The number of the stack pointer in `Frame::registers`.
const RSP: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Register {
    pub name: &'static str,
    pub value: u64,
    /// What it points to, if that is known.
    pub meaning: Option<String>,
}

/// Eight bytes of the stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub address: u64,
    pub value: u64,
    pub meaning: Option<String>,
    /// Whether a function returns to `value`.
    pub is_return: bool,
}

pub struct Halt {
    pub hit: Hit,
    pub cause: Cause,
    pub place: Option<Place>,
    pub code: Option<Code>,
    pub registers: Vec<Register>,
    /// From the top, which is the newest value.
    pub stack: Vec<Slot>,
    /// Where the functions that led to this one continue, nearest first.
    pub callers: Vec<Place>,
}

impl Halt {
    pub fn new(process: &Process, locator: &mut Locator<'_>, cause: Cause, hit: Hit) -> Self {
        let frames = locator.frames(&hit, MOST_CALLERS);
        let registers = hit.registers.iter().map(|(name, value)| Register {
            name,
            value: *value,
            meaning: meaning(process, locator, *value),
        });
        let registers = registers.collect();
        let slots = (0..SLOTS).map_while(|index| {
            let address = hit.rsp.checked_add(index * 8)?;
            let bytes = process.read(address, 8).ok()?;
            Some((address, u64::from_le_bytes(bytes.try_into().ok()?)))
        });
        let slots: Vec<(u64, u64)> = slots.collect();
        let stack = slots.into_iter().map(|(address, value)| {
            // The address is taken from the stack when a function returns.
            let caller = frames.iter().find(|(frame, _)| {
                frame.registers[RSP].wrapping_sub(8) == address && frame.rip == value
            });
            Slot {
                address,
                value,
                meaning: match caller {
                    Some((_, place)) => Some(format!("returns to {place}")),
                    None => meaning(process, locator, value),
                },
                is_return: caller.is_some(),
            }
        });
        let stack = stack.collect();
        Self {
            cause,
            place: locator.place(hit.rip),
            code: locator.code_around(hit.rip),
            registers,
            stack,
            callers: frames.into_iter().map(|(_, place)| place).collect(),
            hit,
        }
    }

    pub fn module(&self) -> Option<&Module> {
        self.code.as_ref().map(|code| &code.module)
    }

    /// The one that runs next.
    pub fn instruction(&self) -> Option<&Instruction> {
        let code = self.code.as_ref()?.instructions.iter();
        code.into_iter().find(|i| i.address == self.hit.rip)
    }

    /// Whether the next instruction jumps. `None` if it has no condition.
    pub fn will_jump(&self) -> Option<bool> {
        let instruction = self.instruction()?;
        let is_branch = instruction.flow == Flow::Branch;
        let name = instruction.text.split(' ').next()?;
        is_branch.then(|| holds(name, self.hit.flags))?
    }
}

/// Whether a conditional jump happens with these flags.
fn holds(name: &str, flags: u32) -> Option<bool> {
    let flag = |bit: u32| flags >> bit & 1 == 1;
    let (carry, parity, zero, sign, overflow) = (flag(0), flag(2), flag(6), flag(7), flag(11));
    Some(match name {
        "je" => zero,
        "jne" => !zero,
        "jb" => carry,
        "jae" => !carry,
        "jbe" => carry || zero,
        "ja" => !carry && !zero,
        "jl" => sign != overflow,
        "jge" => sign == overflow,
        "jle" => zero || sign != overflow,
        "jg" => !zero && sign == overflow,
        "js" => sign,
        "jns" => !sign,
        "jo" => overflow,
        "jno" => !overflow,
        "jp" => parity,
        "jnp" => !parity,
        _ => return None,
    })
}

/// What a value points to, if it is in a file or at a text.
fn meaning(process: &Process, locator: &mut Locator<'_>, value: u64) -> Option<String> {
    // The first pages never exist, so that small numbers are no addresses.
    if value < 0x10000 {
        return None;
    }
    text_at(process, value).or_else(|| Some(locator.place(value)?.to_string()))
}

fn text_at(process: &Process, address: u64) -> Option<String> {
    // The text can be at the end of the readable memory.
    let bytes = [MOST_TEXT, 16]
        .into_iter()
        .find_map(|len| process.read(address, len).ok())?;
    let text = read_text(&bytes)?;
    Some(format!("\"{}\"", clean(&text)))
}

/// The text at the start of `bytes`, if there is one of at least four letters.
fn read_text(bytes: &[u8]) -> Option<String> {
    let is_letter = |byte: u8| (b' '..=b'~').contains(&byte);
    let narrow: String = (bytes.iter())
        .take_while(|byte| is_letter(**byte))
        .map(|byte| char::from(*byte))
        .collect();
    let (pairs, _) = bytes.as_chunks::<2>();
    let wide: String = (pairs.iter())
        .take_while(|[low, high]| is_letter(*low) && *high == 0)
        .map(|[low, _]| char::from(*low))
        .collect();
    let (text, len) = if narrow.len() >= wide.len() {
        let len = narrow.len();
        (narrow, len)
    } else {
        let len = wide.len() * 2;
        (wide, len)
    };
    // Machine code and numbers can look like a few letters. A text goes on to
    // its end, or is longer than what was read.
    let is_complete = bytes.get(len).is_none_or(|end| *end == 0);
    (text.len() >= 4 && is_complete).then_some(text)
}

/// Runs the next instruction. If it calls a function, that runs as a whole.
pub fn step_over(halt: &Halt) -> Next {
    match halt.instruction() {
        Some(instruction) if instruction.is_call || instruction.repeats => Next::Until {
            address: instruction.end(),
            rsp: halt.hit.rsp,
        },
        _ => Next::Step,
    }
}

/// Runs until the current function is back in the one that called it.
pub fn step_out(locator: &mut Locator<'_>, hit: &Hit) -> Result<Next> {
    let frames = locator.frames(hit, 1);
    let (caller, _) = frames.first().ok_or_else(|| {
        Error::InvalidInput("the function that called this one is not known".into())
    })?;
    Ok(Next::Until {
        address: caller.rip,
        rsp: caller.registers[RSP],
    })
}

impl fmt::Display for Halt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cause = match self.cause {
            Cause::Breakpoint => "breakpoint",
            Cause::Step => "step",
        };
        let place = self.place.as_ref().map(Place::to_string);
        let place = place.unwrap_or_else(|| Hex(self.hit.rip).to_string());
        writeln!(f, "{place}  thread {}, {cause}", self.hit.thread_id)?;
        if let Some(code) = &self.code {
            let lines = code.instructions.iter();
            let lines = lines.skip_while(|i| i.end() <= self.hit.rip).take(4);
            for line in lines {
                let mark = if line.address == self.hit.rip {
                    '>'
                } else {
                    ' '
                };
                let rva = Hex(line.address - code.module.base).to_string();
                write!(f, "  {mark} +{rva:<10} {}", line.text)?;
                match self.will_jump().filter(|_| mark == '>') {
                    Some(true) => write!(f, "    (it will jump)")?,
                    Some(false) => write!(f, "    (it will not jump)")?,
                    None => {}
                }
                writeln!(f)?;
            }
        }
        for (index, register) in self.registers.iter().enumerate() {
            let label = if index == 0 { "registers" } else { "" };
            let meaning = register.meaning.as_deref().unwrap_or_default();
            let line = format!(
                "    {label:<9}  {:<4} {:<18}  {meaning}",
                register.name,
                Hex(register.value).to_string()
            );
            writeln!(f, "{}", line.trim_end())?;
        }
        for (index, slot) in self.stack.iter().take(SHOWN_SLOTS).enumerate() {
            let label = if index == 0 { "stack" } else { "" };
            let meaning = slot.meaning.as_deref().unwrap_or_default();
            let line = format!(
                "    {label:<9}  +{:<3x} {:<18}  {meaning}",
                slot.address - self.hit.rsp,
                Hex(slot.value).to_string()
            );
            writeln!(f, "{}", line.trim_end())?;
        }
        for (index, caller) in self.callers.iter().enumerate() {
            let label = if index == 0 { "callers" } else { "" };
            writeln!(f, "    {label:<9}  {caller}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jumps_follow_the_flags() {
        const ZERO: u32 = 1 << 6;
        const SIGN: u32 = 1 << 7;
        const OVERFLOW: u32 = 1 << 11;
        assert_eq!(holds("je", ZERO), Some(true));
        assert_eq!(holds("jne", ZERO), Some(false));
        assert_eq!(holds("jl", SIGN), Some(true));
        assert_eq!(holds("jl", SIGN | OVERFLOW), Some(false));
        assert_eq!(holds("jg", ZERO), Some(false));
        assert_eq!(holds("ja", 0), Some(true));
        assert_eq!(holds("jbe", 1), Some(true));
        assert_eq!(holds("loop", 0), None);
    }

    #[test]
    fn only_whole_texts_are_told() {
        assert_eq!(read_text(b"health\0x").as_deref(), Some("health"));
        assert_eq!(read_text(b"g\0o\0l\0d\0\0\0").as_deref(), Some("gold"));
        assert_eq!(read_text(b"long text").as_deref(), Some("long text"));
        assert_eq!(read_text(b"abc\0"), None);
        assert_eq!(read_text(b"H\x89\\$\x08"), None);
        assert_eq!(read_text(b"code\x90"), None);
        assert_eq!(read_text(b""), None);
    }
}
