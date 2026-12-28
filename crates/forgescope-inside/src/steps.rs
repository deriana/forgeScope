//! Says in words what a step of a function does and how it ends.

use forgescope_binary::{Block, Exit, Way};
use serde::Serialize;

use crate::structure::hex;
use crate::{Code, CodeLine};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeedKind {
    /// Uses a text.
    Text,
    /// Calls a function of the same file.
    Own,
    /// Calls or uses something else that has a name.
    Named,
    /// Calls a position that is only known while it runs.
    Calculated,
}

/// Something that a step does, apart from calculating.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deed {
    pub text: String,
    pub kind: DeedKind,
    /// The function that it calls in the same file.
    pub target: Option<u64>,
}

/// The lines of the code that belong to a step.
pub fn lines<'a>(code: &'a Code, block: &Block) -> &'a [CodeLine] {
    code.lines.get(block.code.clone()).unwrap_or_default()
}

pub fn deeds(code: &Code, block: &Block) -> Vec<Deed> {
    let lines = lines(code, block);
    let found = lines.iter().enumerate().filter_map(|(index, line)| {
        let is_call = line.text.starts_with("call");
        // `ending` tells where a jump at the end leads to.
        let is_end = index + 1 == lines.len() && line.text.starts_with('j');
        if !is_call && (is_end || line.note.is_none()) {
            return None;
        }
        let target = line.target.filter(|_| is_call);
        let (text, kind) = match (&line.note, target) {
            (Some(note), _) if note.starts_with('"') => (note.clone(), DeedKind::Text),
            (Some(note), Some(_)) => (format!("calls {note}"), DeedKind::Own),
            (Some(note), None) if is_call => (format!("calls {note}"), DeedKind::Named),
            (Some(note), None) => (format!("uses {note}"), DeedKind::Named),
            (None, Some(target)) => (format!("calls +{}", hex(target)), DeedKind::Own),
            (None, None) => ("calls a calculated position".into(), DeedKind::Calculated),
        };
        Some(Deed { text, kind, target })
    });
    found.collect()
}

/// How the function is left in this step, if it is.
pub fn ending(code: &Code, block: &Block) -> Option<String> {
    Some(match block.exit? {
        Exit::Returns => "returns".into(),
        Exit::Stops => "stops the program here".into(),
        Exit::Leaves(rva) => {
            let last = lines(code, block).last();
            let name = last.and_then(|line| line.note.clone());
            format!(
                "goes on in {}",
                name.unwrap_or_else(|| format!("+{}", hex(rva)))
            )
        }
        Exit::Unknown => "goes on at a calculated position".into(),
        Exit::Ends => "does not come back from here".into(),
    })
}

/// A step for other programs, such as an AI.
#[derive(Debug, Serialize)]
pub struct Step {
    pub rva: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub does: Vec<String>,
    /// What `yes` and `no` in `next` answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub next: Vec<Next>,
    /// How the function is left. With a condition, only if that is true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    /// Whether anything visible leads here from the beginning.
    pub is_reached: bool,
}

#[derive(Debug, Serialize)]
pub struct Next {
    pub rva: String,
    pub when: &'static str,
    /// Whether it goes back to a step that already ran.
    pub repeats: bool,
}

impl Step {
    pub fn new(code: &Code, block: &Block) -> Self {
        let position = |block: &Block| {
            let first = lines(code, block).first();
            hex(first.map_or(code.start, |line| line.rva))
        };
        let next = block.next.iter().filter_map(|edge| {
            Some(Next {
                rva: position(code.blocks.get(edge.to)?),
                when: match edge.way {
                    Way::Always => "always",
                    Way::Yes => "yes",
                    Way::No => "no",
                    Way::Case => "case",
                },
                repeats: edge.is_loop,
            })
        });
        Self {
            rva: position(block),
            does: deeds(code, block)
                .into_iter()
                .map(|deed| deed.text)
                .collect(),
            condition: block.condition.clone(),
            next: next.collect(),
            end: ending(code, block),
            is_reached: block.is_reached,
        }
    }
}
