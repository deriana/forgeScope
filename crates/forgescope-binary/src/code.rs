//! Decodes x86 machine code.

use iced_x86::{Code, Decoder, DecoderOptions, FlowControl, Formatter, IntelFormatter, OpKind};

use crate::Flow;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub address: u64,
    pub bytes: Vec<u8>,
    pub text: String,
    pub is_call: bool,
    /// What the CPU does afterwards.
    pub flow: Flow,
    /// Copies or fills memory in a loop of its own, such as `rep movsb`.
    pub repeats: bool,
    /// Where a call or jump leads to, unless that is only known while it runs.
    pub target: Option<u64>,
    /// The address of a variable or pointer that it uses, if it is at a fixed
    /// distance from the code. Only x86_64 has this.
    pub memory: Option<u64>,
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
                flow: flow(&instruction),
                repeats: instruction.is_string_instruction()
                    && (instruction.has_rep_prefix() || instruction.has_repne_prefix()),
                target: matches!(
                    instruction.op0_kind(),
                    OpKind::NearBranch16 | OpKind::NearBranch32 | OpKind::NearBranch64
                )
                .then(|| instruction.near_branch_target()),
                memory: instruction
                    .is_ip_rel_memory_operand()
                    .then(|| instruction.ip_rel_memory_address()),
            };
            start = end;
            decoded
        })
        .collect()
}

fn flow(instruction: &iced_x86::Instruction) -> Flow {
    /// Ends a Windows program at once.
    const FAST_FAIL: u8 = 0x29;
    match instruction.flow_control() {
        FlowControl::ConditionalBranch => Flow::Branch,
        FlowControl::UnconditionalBranch | FlowControl::IndirectBranch => Flow::Jump,
        FlowControl::Return => Flow::Return,
        FlowControl::Exception => Flow::Stop,
        FlowControl::Interrupt => match instruction.code() {
            Code::Int3 => Flow::Stop,
            Code::Int_imm8 if instruction.immediate8() == FAST_FAIL => Flow::Stop,
            _ => Flow::Next,
        },
        _ => Flow::Next,
    }
}

/// The number of instructions up to the one after which the CPU never goes on,
/// unless an earlier jump leads behind it.
pub fn len_of_function(code: &[Instruction]) -> usize {
    let mut farthest = 0;
    for (index, instruction) in code.iter().enumerate() {
        let is_last = !matches!(instruction.flow, Flow::Next | Flow::Branch);
        if is_last && farthest < instruction.end() {
            return index + 1;
        }
        // A jump far away leads to another function.
        let is_near = |target: &u64| code.last().is_some_and(|last| *target <= last.address);
        if let Some(target) = instruction.target.filter(is_near)
            && !instruction.is_call
        {
            farthest = farthest.max(target);
        }
    }
    code.len()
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
        assert_eq!([code[3].target, code[4].target], [Some(0x1010), None]);
    }

    #[test]
    fn positions_next_to_the_code_are_known() {
        // call qword ptr [rip+0x10]
        let code = decode(&[0xff, 0x15, 0x10, 0, 0, 0], 0x1000, true);
        assert_eq!((code[0].memory, code[0].target), (Some(0x1016), None));
        assert!(code[0].is_call);
    }

    #[test]
    fn functions_end_where_nothing_leads_further() {
        // je +1; ret; nop; ret; push rbp
        let code = decode(&[0x74, 0x01, 0xc3, 0x90, 0xc3, 0x55], 0x1000, true);
        assert_eq!(len_of_function(&code), 4);
        // jmp qword ptr [rip]; jmp qword ptr [rip]
        let jump = [0xff, 0x25, 0, 0, 0, 0];
        let code = decode(&jump.repeat(2), 0x1000, true);
        assert_eq!(len_of_function(&code), 1);
        let code = decode(&[0x90, 0x90], 0x1000, true);
        assert_eq!(len_of_function(&code), 2);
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
