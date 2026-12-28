//! Splits a function into blocks: code that always runs from its first to its
//! last instruction. The jumps between them show decisions and loops.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::{Binary, Instruction};

/// How far before a jump the address of its table can be.
const TABLE_DISTANCE: usize = 16;

/// Larger tables are most likely something else.
const MOST_CASES: usize = 1024;

/// What the CPU does after an instruction. Calls come back, so they go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Next,
    /// Jumps only under a condition.
    Branch,
    Jump,
    Return,
    /// Ends the program or leads to an error.
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The indexes of its instructions.
    pub code: Range<usize>,
    /// What has to be true for `Way::Yes`, such as `eax == 0`.
    pub condition: Option<String>,
    pub next: Vec<Edge>,
    /// How the function is left here, if it is.
    pub exit: Option<Exit>,
    /// `false` if nothing visible leads here from the beginning. Such code
    /// handles errors, or is reached through a position that is calculated.
    pub is_reached: bool,
}

/// A way from one block to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    /// The index of the other block.
    pub to: usize,
    pub way: Way,
    /// Whether it leads back to a block that already ran.
    pub is_loop: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Always,
    /// If the condition is true.
    Yes,
    No,
    /// One of several, which a number chooses.
    Case,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Returns,
    Stops,
    /// Goes on in another function, or in the one whose pointer is there.
    Leaves(u64),
    /// Goes on at a position that is only known while it runs.
    Unknown,
    /// The rest is not a part of this code. This is usual after a call that
    /// never comes back.
    Ends,
}

impl Binary {
    /// The blocks of `code`, which is a whole function as from `code_at`. `data`
    /// is the whole file. The first block is where it begins.
    pub fn blocks(&self, data: &[u8], code: &[Instruction]) -> Vec<Block> {
        let index_of = |rva: u64| code.binary_search_by_key(&rva, |i| i.address).ok();
        let mut starts = BTreeSet::from([0]);
        let mut cases = BTreeMap::new();
        for (index, instruction) in code.iter().enumerate() {
            if instruction.flow == Flow::Next {
                continue;
            }
            starts.insert(index + 1);
            if matches!(instruction.flow, Flow::Branch | Flow::Jump) {
                starts.extend(instruction.target.and_then(index_of));
            }
            if instruction.flow == Flow::Jump && instruction.target.is_none() {
                let found = self.cases(data, code, index);
                starts.extend(&found);
                cases.insert(index, found);
            }
        }
        starts.insert(code.len());
        let starts: Vec<usize> = starts.into_iter().collect();
        let block_at = |index: usize| starts.binary_search(&index).ok();

        let blocks = starts.windows(2).map(|pair| {
            let last = &code[pair[1] - 1];
            let edge = |to, way| Edge {
                to,
                way,
                is_loop: false,
            };
            let mut next = Vec::new();
            let mut exit = None;
            let mut go_to = |rva: u64, way| match index_of(rva).and_then(block_at) {
                Some(to) => next.push(edge(to, way)),
                None => exit = Some(Exit::Leaves(rva)),
            };
            match (last.flow, last.target) {
                (Flow::Branch, Some(target)) => go_to(target, Way::Yes),
                (Flow::Jump, Some(target)) => go_to(target, Way::Always),
                (Flow::Jump, None) => {
                    let found = cases.get(&(pair[1] - 1)).into_iter().flatten();
                    next.extend(found.filter_map(|to| Some(edge(block_at(*to)?, Way::Case))));
                    exit = match last.memory {
                        Some(pointer) => Some(Exit::Leaves(pointer)),
                        None => next.is_empty().then_some(Exit::Unknown),
                    };
                }
                (Flow::Return, _) => exit = Some(Exit::Returns),
                (Flow::Stop, _) => exit = Some(Exit::Stops),
                (Flow::Next | Flow::Branch, _) => {}
            }
            if matches!(last.flow, Flow::Next | Flow::Branch) {
                let way = if last.flow == Flow::Next {
                    Way::Always
                } else {
                    Way::No
                };
                if pair[1] < code.len() {
                    next.extend(block_at(pair[1]).map(|to| edge(to, way)));
                } else {
                    exit = exit.or(Some(Exit::Ends));
                }
            }
            Block {
                condition: (last.flow == Flow::Branch).then(|| condition(&code[pair[0]..pair[1]])),
                code: pair[0]..pair[1],
                next,
                exit,
                is_reached: false,
            }
        });
        let mut blocks: Vec<Block> = blocks.collect();
        find_loops(&mut blocks);
        without_padding(blocks, code)
    }

    /// Where the jump at `index` can lead to, as indexes of instructions. Some
    /// compilers write the distances from the table to each case into it.
    fn cases(&self, data: &[u8], code: &[Instruction], index: usize) -> BTreeSet<usize> {
        let mut found = BTreeSet::new();
        let before = code[..index].iter().rev().take(TABLE_DISTANCE);
        let table = before
            .take_while(|instruction| instruction.flow == Flow::Next)
            .filter(|instruction| instruction.text.starts_with("lea "))
            .filter_map(|instruction| instruction.memory)
            .find(|rva| {
                self.section_at(*rva)
                    .is_some_and(|section| !section.execute)
            });
        let Some(table) = table else {
            return found;
        };
        // Another table can follow right behind it.
        let others = code.iter().filter_map(|instruction| instruction.memory);
        let end = others.filter(|other| *other > table).min();
        for entry in 0..MOST_CASES as u64 {
            let rva = table + entry * 4;
            if end.is_some_and(|end| rva >= end) {
                break;
            }
            let bytes = self.offset_of(rva).and_then(|offset| {
                let start = usize::try_from(offset).ok()?;
                data.get(start..start.checked_add(4)?)?.try_into().ok()
            });
            let target = bytes
                .and_then(|bytes| table.checked_add_signed(i32::from_le_bytes(bytes).into()))
                .and_then(|rva| code.binary_search_by_key(&rva, |i| i.address).ok());
            match target {
                Some(target) => found.insert(target),
                None => break,
            };
        }
        found
    }
}

/// Follows all ways from the beginning. One that leads to a block on the current
/// way is a loop.
fn find_loops(blocks: &mut [Block]) {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        New,
        OnWay,
        Done,
    }
    let mut states = vec![State::New; blocks.len()];
    for root in 0..blocks.len() {
        if states[root] != State::New {
            continue;
        }
        states[root] = State::OnWay;
        // The blocks on the way, with the next edge to look at.
        let mut way = vec![(root, 0)];
        while let Some((block, edge)) = way.last_mut() {
            let current = *block;
            blocks[current].is_reached |= root == 0;
            let Some(next) = blocks[current].next.get_mut(*edge) else {
                states[current] = State::Done;
                way.pop();
                continue;
            };
            *edge += 1;
            match states[next.to] {
                State::OnWay => next.is_loop = true,
                State::New => {
                    states[next.to] = State::OnWay;
                    let to = next.to;
                    way.push((to, 0));
                }
                State::Done => {}
            }
        }
    }
}

/// Leaves out what only fills the space between two blocks.
fn without_padding(blocks: Vec<Block>, code: &[Instruction]) -> Vec<Block> {
    let used: BTreeSet<usize> = (blocks.iter())
        .flat_map(|block| block.next.iter().map(|edge| edge.to))
        .collect();
    let is_padding = |index: usize, block: &Block| {
        let mut code = code[block.code.clone()].iter();
        let is_used = block.is_reached || used.contains(&index);
        !is_used && code.all(|i| i.text.starts_with("int3") || i.text.contains("nop"))
    };
    let mut count = 0;
    let places: Vec<Option<usize>> = blocks
        .iter()
        .enumerate()
        .map(|(index, block)| {
            let place = (!is_padding(index, block)).then_some(count);
            count += usize::from(place.is_some());
            place
        })
        .collect();
    let blocks = blocks.into_iter().zip(&places);
    let kept = blocks.filter(|(_, place)| place.is_some());
    kept.map(|(mut block, _)| {
        block.next.retain_mut(|edge| match places[edge.to] {
            Some(place) => {
                edge.to = place;
                true
            }
            None => false,
        });
        block
    })
    .collect()
}

/// Says when the jump at the end of a block happens. Most jumps follow a
/// comparison, and both together make one condition.
fn condition(block: &[Instruction]) -> String {
    let Some((jump, before)) = block.split_last() else {
        return String::new();
    };
    let name = jump.text.split(' ').next().unwrap_or_default();
    // These do not change the result of a comparison.
    let keeps = |i: &&Instruction| i.text.starts_with("mov") || i.text.starts_with("lea ");
    let compared = before.iter().rev().find(|i| !keeps(i));
    let parts = compared.and_then(|compared| {
        let (kind, values) = compared.text.split_once(' ')?;
        let (left, right) = values.split_once(", ")?;
        Some((kind, left, right))
    });
    let sign = match name {
        "je" => Some("=="),
        "jne" => Some("!="),
        "jl" | "jb" => Some("<"),
        "jle" | "jbe" => Some("<="),
        "jg" | "ja" => Some(">"),
        "jge" | "jae" => Some(">="),
        _ => None,
    };
    match (parts, sign, name) {
        (Some(("cmp", left, right)), Some(sign), _) => format!("{left} {sign} {right}"),
        (Some(("test", left, right)), Some(sign), _) if left == right => {
            // It compares with zero, so these two cannot happen or always do.
            match name {
                "jb" => "never".into(),
                "jae" => "always".into(),
                _ => format!("{left} {sign} 0"),
            }
        }
        (Some(("test", left, right)), None, "js") if left == right => format!("{left} < 0"),
        (Some(("test", left, right)), None, "jns") if left == right => format!("{left} >= 0"),
        (Some(("test", left, right)), Some(sign @ ("==" | "!=")), _) => {
            format!("({left} & {right}) {sign} 0")
        }
        // The CPU remembers whether the last result was zero.
        (_, Some("=="), _) => "the last result is 0".into(),
        (_, Some("!="), _) => "the last result is not 0".into(),
        _ => format!("{name} applies"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode, tests};

    fn blocks(bytes: &[u8]) -> Vec<Block> {
        let code = decode(bytes, 0x1000, true);
        tests::binary().blocks(&[], &code)
    }

    fn edges(block: &Block) -> Vec<(usize, Way, bool)> {
        let next = block.next.iter();
        next.map(|edge| (edge.to, edge.way, edge.is_loop)).collect()
    }

    #[test]
    fn decisions_lead_to_two_blocks() {
        // test eax, eax; je +2; inc ecx; ret
        let blocks = blocks(&[0x85, 0xc0, 0x74, 0x02, 0xff, 0xc1, 0xc3]);
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].condition.as_deref(), Some("eax == 0"));
        assert_eq!(
            edges(&blocks[0]),
            [(2, Way::Yes, false), (1, Way::No, false)]
        );
        assert_eq!(edges(&blocks[1]), [(2, Way::Always, false)]);
        assert_eq!(blocks[2].exit, Some(Exit::Returns));
        assert!(blocks.iter().all(|block| block.is_reached));
    }

    #[test]
    fn loops_lead_back() {
        // nop; dec ecx; cmp ecx, 5; mov eax, edx; jg to the dec; ret
        let code = [
            0x90, 0xff, 0xc9, 0x83, 0xf9, 0x05, 0x89, 0xd0, 0x7f, 0xf7, 0xc3,
        ];
        let blocks = blocks(&code);
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[1].condition.as_deref(), Some("ecx > 5"));
        assert_eq!(
            edges(&blocks[1]),
            [(1, Way::Yes, true), (2, Way::No, false)]
        );
    }

    #[test]
    fn every_way_out_is_known() {
        // jmp far away; int3; jmp rax; ud2
        let code = [0xe9, 0, 1, 0, 0, 0xcc, 0xff, 0xe0, 0x0f, 0x0b];
        let blocks = blocks(&code);
        let exits: Vec<_> = blocks.iter().map(|block| block.exit).collect();
        // The int3 only fills space.
        let expected = [Exit::Leaves(0x1105), Exit::Unknown, Exit::Stops];
        assert_eq!(exits, expected.map(Some));
        assert!(blocks[0].is_reached && !blocks[1].is_reached);
        // A call that never comes back can be the last instruction.
        let code = [0xe8, 0, 1, 0, 0];
        assert_eq!(super::tests::blocks(&code)[0].exit, Some(Exit::Ends));
        assert!(super::tests::blocks(&[]).is_empty());
    }

    #[test]
    fn tables_lead_to_each_case() {
        // lea rcx, [0x3000]; jmp rax; ret; ret; ret
        let mut code = vec![0x48, 0x8d, 0x0d, 0xf9, 0x1f, 0, 0, 0xff, 0xe0];
        code.extend([0xc3; 3]);
        // The distances from 0x3000 to the second and third ret, and an end.
        let mut data = vec![0; 0x1600];
        for (index, rva) in [0x100a_i32, 0x100b, 0].into_iter().enumerate() {
            let at = 0x1400 + index * 4;
            data[at..at + 4].copy_from_slice(&(rva - 0x3000).to_le_bytes());
        }
        let code = decode(&code, 0x1000, true);
        let blocks = tests::binary().blocks(&data, &code);
        assert_eq!(
            edges(&blocks[0]),
            [(2, Way::Case, false), (3, Way::Case, false)]
        );
        assert_eq!(blocks[0].exit, None);
        assert!(!blocks[1].is_reached);
    }

    #[test]
    fn bytes_that_are_no_code_have_valid_blocks() {
        let mut number = 1_u32;
        for _ in 0..200 {
            let bytes: Vec<u8> = (0..300)
                .map(|_| {
                    number = number.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    // Short jumps are common, so that there is much to connect.
                    let byte = (number >> 24) as u8;
                    if byte < 60 { 0x70 + byte % 16 } else { byte }
                })
                .collect();
            let code = decode(&bytes, 0x1000, true);
            let blocks = tests::binary().blocks(&bytes, &code);
            assert!(blocks[0].is_reached && blocks[0].code.start == 0);
            for block in &blocks {
                assert!(!block.code.is_empty() && block.code.end <= code.len());
                assert!(block.next.iter().all(|edge| edge.to < blocks.len()));
                assert!(!block.next.is_empty() || block.exit.is_some());
            }
        }
    }

    #[test]
    fn conditions_are_only_told_if_they_are_certain() {
        let told = |bytes: &[u8]| condition(&decode(bytes, 0x1000, true));
        // test al, 4; jne
        assert_eq!(told(&[0xa8, 0x04, 0x75, 0x00]), "(al & 4) != 0");
        // test eax, eax; js
        assert_eq!(told(&[0x85, 0xc0, 0x78, 0x00]), "eax < 0");
        // cmp ecx, 5; dec ecx; je
        let changed = [0x83, 0xf9, 0x05, 0xff, 0xc9, 0x74, 0x00];
        assert_eq!(told(&changed), "the last result is 0");
        // jp
        assert_eq!(told(&[0x7a, 0x00]), "jp applies");
    }
}
