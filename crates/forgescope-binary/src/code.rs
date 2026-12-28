//! Decodes x86 machine code.

use iced_x86::{Decoder, DecoderOptions, FlowControl, Formatter, IntelFormatter};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub address: u64,
    pub bytes: Vec<u8>,
    pub text: String,
    pub is_call: bool,
    /// Copies or fills memory in a loop of its own, such as `rep movsb`.
    pub repeats: bool,
}

impl Instruction {
    /// Address of the byte after the instruction.
    pub fn end(&self) -> u64 {
        self.address.wrapping_add(self.bytes.len() as u64)
    }
}

/// Decodes `bytes`, which are at `address` in the process, for a CPU in 32-bit
/// or 64-bit mode.
///
/// Instructions have different lengths, so `address` has to be the start of
/// one. The start of a function is a good choice.
pub fn decode(bytes: &[u8], address: u64, is_64: bool) -> Vec<Instruction> {
    let bitness = if is_64 { 64 } else { 32 };
    let mut formatter = IntelFormatter::new();
    let options = formatter.options_mut();
    options.set_hex_prefix("0x");
    options.set_hex_suffix("");
    options.set_uppercase_hex(false);
    options.set_space_after_operand_separator(true);
    options.set_signed_immediate_operands(true);
    options.set_branch_leading_zeros(false);

    let mut start = 0;
    Decoder::with_ip(bitness, bytes, address, DecoderOptions::NONE)
        .iter()
        .map(|instruction| {
            let end = (start + instruction.len()).min(bytes.len());
            let mut text = String::new();
            formatter.format(&instruction, &mut text);
            let decoded = Instruction {
                address: instruction.ip(),
                bytes: bytes[start..end].to_vec(),
                text,
                is_call: matches!(
                    instruction.flow_control(),
                    FlowControl::Call | FlowControl::IndirectCall
                ),
                repeats: instruction.is_string_instruction()
                    && (instruction.has_rep_prefix() || instruction.has_repne_prefix()),
            };
            start = end;
            decoded
        })
        .collect()
}

/// The instruction that ends right before `address`.
pub fn ending_at(code: &[Instruction], address: u64) -> Option<&Instruction> {
    code.iter().find(|instruction| instruction.end() == address)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// sub rsp, 0x38; add dword ptr [rcx+0x10], -7; rep movsb; call; ret
    const CODE: [u8; 16] = [
        0x48, 0x83, 0xec, 0x38, 0x83, 0x41, 0x10, 0xf9, 0xf3, 0xa4, 0xe8, 0x01, 0x00, 0x00, 0x00,
        0xc3,
    ];

    #[test]
    fn instructions_have_text_and_position() {
        let code = decode(&CODE, 0x1000, true);
        let text: Vec<&str> = code.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(
            text,
            [
                "sub rsp, 0x38",
                "add dword ptr [rcx+0x10], -7",
                "rep movsb [rdi], [rsi]",
                "call 0x1010",
                "ret"
            ]
        );
        assert_eq!(code[1].address, 0x1004);
        assert_eq!(code[1].bytes, [0x83, 0x41, 0x10, 0xf9]);
        assert!(code[2].repeats && !code[1].repeats);
        assert!(code[3].is_call && !code[4].is_call);
    }

    #[test]
    fn the_previous_instruction_is_found_by_its_end() {
        let code = decode(&CODE, 0x1000, true);
        assert_eq!(ending_at(&code, 0x1008).unwrap().address, 0x1004);
        assert_eq!(ending_at(&code, 0x1000), None);
        assert_eq!(ending_at(&code, 0x1006), None, "inside an instruction");
    }

    #[test]
    fn bytes_that_are_no_code_do_not_panic() {
        for byte in 0..=u8::MAX {
            for is_64 in [false, true] {
                let code = decode(&[byte; 33], u64::MAX - 8, is_64);
                assert_eq!(code.iter().map(|i| i.bytes.len()).sum::<usize>(), 33);
            }
        }
    }
}
