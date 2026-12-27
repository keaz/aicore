//! Values that an `async` function needs again after an `await`.
//!
//! A poll function starts from its first line each time and jumps to the place
//! where it stopped. A register or a stack slot that was written before the
//! `await` has no value then: `await a() + await b()` adds to a register of an
//! earlier call. `keep_over_suspensions` finds them in the finished text of the
//! function and moves them to the frame of the future. Owned temporaries are in
//! the frame already, so nobody releases what is stored here.

use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Where the kept values go: the LLVM type of the storage and a pointer to it.
pub(super) struct KeepStorage<'a> {
    pub llvm_ty: &'a str,
    pub ptr: &'a str,
    /// The number of slots that are taken.
    pub used: usize,
}

struct Block {
    /// Lines of the block, its label first.
    lines: std::ops::Range<usize>,
    before: Vec<usize>,
}

/// The place of a register in the text. The block is where it has to be
/// known: for an operand of a `phi`, the block that the value comes from.
#[derive(Clone, Copy)]
struct Use {
    block: usize,
    line: usize,
    column: usize,
}

/// What happens to the memory of a stack slot.
#[derive(Default)]
struct SlotUses {
    reads: Vec<Use>,
    /// The first line in each block that sets the whole slot.
    writes: BTreeMap<usize, usize>,
    /// Whether something else knows the address.
    escapes: bool,
}

/// The text of a function, cut into blocks.
struct Text<'a> {
    lines: &'a [String],
    blocks: Vec<Block>,
    labels: HashMap<&'a str, usize>,
    /// Block and line that set a register.
    set_at: HashMap<&'a str, (usize, usize)>,
}

#[derive(Default)]
struct Edits {
    /// New lines for the end of the entry block.
    entry: Vec<String>,
    /// New lines before a line.
    before: BTreeMap<usize, Vec<String>>,
    removed: BTreeSet<usize>,
    /// New names of registers, by line and column.
    renamed: BTreeMap<usize, BTreeMap<usize, (usize, String)>>,
}

/// Rewrites `lines` so that nothing in a register or on the stack has to
/// outlive a suspension, and returns the types of the slots it needs in
/// `storage`. The function goes on at `resume_labels`; `dispatch` is the line
/// of the entry block that starts the jump there. All stack slots have to be in
/// the entry block. The error is an instruction whose type is not known here.
pub(super) fn keep_over_suspensions(
    lines: &mut Vec<String>,
    resume_labels: &BTreeSet<&str>,
    dispatch: &str,
    storage: &KeepStorage,
) -> Result<Vec<String>, String> {
    let mut types = Vec::new();
    if resume_labels.is_empty() {
        return Ok(types);
    }
    let text = Text::new(lines);
    let resumed = resume_labels
        .iter()
        .filter_map(|label| text.labels.get(label).copied())
        .collect::<BTreeSet<_>>();
    let mut edits = Edits::default();

    for (slot, uses) in text.slot_uses() {
        if !uses.escapes
            && text
                .live_into(&uses.reads, &uses.writes)
                .is_disjoint(&resumed)
        {
            continue;
        }
        let (_, line) = text.set_at[slot];
        edits.removed.insert(line);
        edits.entry.push(storage.address(slot, types.len()));
        types.push(type_at(operation(&lines[line]).1).to_string());
    }

    for (register, uses) in text.register_uses() {
        let (block, line) = text.set_at[register];
        let writes = BTreeMap::from([(block, line)]);
        let live = text.live_into(&uses, &writes);
        if live.is_disjoint(&resumed) {
            continue;
        }
        let ty = result_type(&lines[line])
            .or_else(|| uses.iter().find_map(|used| text.type_before(*used)))
            .ok_or_else(|| lines[line].trim().to_string())?;
        let slot = format!("{register}.kept");
        edits.entry.push(storage.address(&slot, types.len()));
        edits
            .lines_before(text.after_phis(line + 1))
            .push(format!("  store {ty} {register}, {ty}* {slot}"));
        let mut loaded_in = BTreeSet::new();
        for used in uses {
            if !live.contains(&used.block) {
                continue;
            }
            let name = format!("{register}.in{}", used.block);
            if loaded_in.insert(used.block) {
                let start = text.blocks[used.block].lines.start + 1;
                edits
                    .lines_before(text.after_phis(start))
                    .push(format!("  {name} = load {ty}, {ty}* {slot}"));
            }
            let renamed = edits.renamed.entry(used.line).or_default();
            renamed.insert(used.column, (register.len(), name));
        }
        types.push(ty);
    }

    edits.apply(lines, dispatch);
    Ok(types)
}

impl KeepStorage<'_> {
    /// The line that gives slot `index` the name `name`.
    fn address(&self, name: &str, index: usize) -> String {
        let (all, ptr, index) = (self.llvm_ty, self.ptr, self.used + index);
        format!("  {name} = getelementptr inbounds {all}, {all}* {ptr}, i32 0, i32 {index}")
    }
}

impl Edits {
    fn lines_before(&mut self, line: usize) -> &mut Vec<String> {
        self.before.entry(line).or_default()
    }

    fn apply(mut self, lines: &mut Vec<String>, dispatch: &str) {
        let old = std::mem::take(lines);
        for (index, mut line) in old.into_iter().enumerate() {
            if line == dispatch {
                lines.append(&mut self.entry);
            }
            lines.extend(self.before.remove(&index).unwrap_or_default());
            let renamed = self.renamed.remove(&index).unwrap_or_default();
            for (column, (length, name)) in renamed.into_iter().rev() {
                line.replace_range(column..column + length, &name);
            }
            if !self.removed.contains(&index) {
                lines.push(line);
            }
        }
    }
}

impl<'a> Text<'a> {
    fn new(lines: &'a [String]) -> Self {
        let mut text = Text {
            lines,
            blocks: Vec::new(),
            labels: HashMap::new(),
            set_at: HashMap::new(),
        };
        for (index, line) in lines.iter().enumerate() {
            if let Some(label) = line.strip_suffix(':').filter(|_| !line.starts_with(' ')) {
                text.labels.insert(label, text.blocks.len());
                text.blocks.push(Block {
                    lines: index..index,
                    before: Vec::new(),
                });
            }
            let block = text.blocks.len() - 1;
            text.blocks[block].lines.end = index + 1;
            if let Some(register) = set_register(line) {
                text.set_at.insert(register, (block, index));
            }
        }
        for block in 0..text.blocks.len() {
            for line in &lines[text.blocks[block].lines.clone()] {
                for (at, _) in line.match_indices("label %") {
                    let label = name_at(line, at + "label ".len());
                    if let Some(&next) = text.labels.get(&label[1..]) {
                        text.blocks[next].before.push(block);
                    }
                }
            }
        }
        text
    }

    /// The registers that `line` uses, with their columns.
    fn registers(&self, line: usize) -> Vec<(usize, &'a str)> {
        let text = self.lines[line].as_str();
        let set = set_register(text).map_or(0, |register| "  ".len() + register.len());
        text[set..]
            .match_indices('%')
            .map(|(at, _)| (set + at, name_at(text, set + at)))
            .filter(|(_, name)| self.set_at.contains_key(name))
            .collect()
    }

    fn uses_in(&self, block: usize) -> impl Iterator<Item = (&'a str, Use)> + '_ {
        self.blocks[block].lines.clone().flat_map(move |line| {
            let is_phi = operation(&self.lines[line]).0 == "phi";
            self.registers(line).into_iter().map(move |(column, name)| {
                let block = if is_phi {
                    self.phi_source(line, column).unwrap_or(block)
                } else {
                    block
                };
                let used = Use {
                    block,
                    line,
                    column,
                };
                (name, used)
            })
        })
    }

    /// The block that the operand at `column` of a `phi` comes from.
    fn phi_source(&self, line: usize, column: usize) -> Option<usize> {
        let rest = &self.lines[line][column..];
        let label = name_at(rest, rest.find(", %")? + ", ".len());
        self.labels.get(&label[1..]).copied()
    }

    /// Uses of the registers that are set after the entry block, which runs
    /// each time.
    fn register_uses(&self) -> BTreeMap<&'a str, Vec<Use>> {
        let mut all: BTreeMap<&str, Vec<Use>> = BTreeMap::new();
        for block in 1..self.blocks.len() {
            for (name, used) in self.uses_in(block) {
                let (set_in, _) = self.set_at[name];
                if set_in != 0 && set_in != used.block {
                    all.entry(name).or_default().push(used);
                }
            }
        }
        all
    }

    fn slot_uses(&self) -> BTreeMap<&'a str, SlotUses> {
        let mut all: BTreeMap<&str, SlotUses> = BTreeMap::new();
        // Registers with an address in a slot, with that slot.
        let mut addresses: HashMap<&str, &str> = HashMap::new();
        for line in self.blocks[0].lines.clone() {
            if operation(&self.lines[line]).0 == "alloca" {
                let slot = set_register(&self.lines[line]).expect("an alloca has a name");
                all.insert(slot, SlotUses::default());
                addresses.insert(slot, slot);
            }
        }
        for block in 1..self.blocks.len() {
            for (name, used) in self.uses_in(block) {
                let Some(&slot) = addresses.get(name) else {
                    continue;
                };
                let text = self.lines[used.line].as_str();
                let uses = all.get_mut(slot).expect("every slot is known");
                match operation(text).0 {
                    "bitcast" | "getelementptr" => {
                        addresses.insert(set_register(text).expect("it has a result"), slot);
                    }
                    "store" if is_store_target(text, used.column) => {
                        if name == slot {
                            uses.writes.entry(block).or_insert(used.line);
                        } else {
                            uses.reads.push(used);
                        }
                    }
                    "load" | "call" | "icmp" => uses.reads.push(used),
                    _ => uses.escapes = true,
                }
            }
        }
        all
    }

    /// The blocks that need a value from before their first line: `uses` are
    /// the places that need it, `writes` the lines that set it.
    fn live_into(&self, uses: &[Use], writes: &BTreeMap<usize, usize>) -> BTreeSet<usize> {
        let mut live = BTreeSet::new();
        let mut open = uses
            .iter()
            .filter(|used| {
                let is_in_block = self.blocks[used.block].lines.contains(&used.line);
                // The operand of a `phi` is needed at the end of its block.
                let set = writes.get(&used.block);
                set.is_none_or(|line| is_in_block && *line > used.line)
            })
            .map(|used| used.block)
            .collect::<Vec<_>>();
        while let Some(block) = open.pop() {
            if live.insert(block) {
                let before = self.blocks[block].before.iter();
                open.extend(before.filter(|block| !writes.contains_key(block)));
            }
        }
        live
    }

    /// The first line from `line` on that is no `phi`.
    fn after_phis(&self, mut line: usize) -> usize {
        while operation(&self.lines[line]).0 == "phi" {
            line += 1;
        }
        line
    }

    /// The type in front of an operand, when it has one there.
    fn type_before(&self, used: Use) -> Option<String> {
        let text = self.lines[used.line][..used.column].trim_end();
        let start = type_start(text)?;
        let ty = type_at(&text[start..]);
        (start + ty.len() == text.len()).then(|| ty.to_string())
    }
}

/// The register that `line` sets.
pub(super) fn set_register(line: &str) -> Option<&str> {
    let (name, _) = line.strip_prefix("  ")?.split_once(" = ")?;
    name.starts_with('%').then_some(name)
}

/// The name that starts at `start` with a `%`.
fn name_at(line: &str, start: usize) -> &str {
    let rest = &line[start..];
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '$');
    let end = rest[1..].find(|c| !is_part(c));
    end.map_or(rest, |end| &rest[..end + 1])
}

/// The operation of `line` and what follows it.
pub(super) fn operation(line: &str) -> (&str, &str) {
    let text = match set_register(line) {
        Some(register) => &line["  ".len() + register.len() + " = ".len()..],
        None => line.trim_start(),
    };
    let text = text.strip_prefix("tail ").unwrap_or(text);
    text.split_once(' ').unwrap_or((text, ""))
}

/// Whether the operand at `column` of a `store` is the address: nothing but
/// the debug location follows it.
fn is_store_target(line: &str, column: usize) -> bool {
    let rest = &line[column + name_at(line, column).len()..];
    rest.is_empty() || rest.starts_with(", !") || rest.starts_with(", align")
}

fn is_type_start(text: &str) -> bool {
    let word = text.split(|c: char| !c.is_ascii_alphanumeric()).next();
    text.starts_with(['{', '[', '<', '%'])
        || word.is_some_and(|word| {
            matches!(word, "void" | "float" | "double" | "ptr")
                || word.strip_prefix('i').is_some_and(|width| {
                    !width.is_empty() && width.bytes().all(|byte| byte.is_ascii_digit())
                })
        })
}

/// The type at the start of `text`.
pub(super) fn type_at(text: &str) -> &str {
    let mut end = match text.chars().next() {
        Some('{' | '[' | '<' | '(') => closing(text),
        Some('%') => name_at(text, 0).len(),
        _ => {
            let word = text.find(|c: char| !c.is_ascii_alphanumeric());
            word.unwrap_or(text.len())
        }
    };
    // A pointer to a function: `i64 (i8*)*`.
    if text[end..].starts_with(" (") {
        let arguments = end + 1 + closing(&text[end + 1..]);
        if text[arguments..].starts_with('*') {
            end = arguments;
        }
    }
    end += text[end..].bytes().take_while(|byte| *byte == b'*').count();
    &text[..end]
}

/// Where the bracket that `text` starts with ends.
fn closing(text: &str) -> usize {
    let mut depth = 0usize;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'{' | b'[' | b'<' | b'(' => depth += 1,
            b'}' | b']' | b'>' | b')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return index + 1;
        }
    }
    text.len()
}

/// Where the type at the end of `text` starts.
fn type_start(text: &str) -> Option<usize> {
    let text = text.trim_end_matches('*');
    let mut depth = 0usize;
    let mut start = None;
    for (index, byte) in text.bytes().enumerate().rev() {
        match byte {
            b'}' | b']' | b'>' | b')' => depth += 1,
            b'{' | b'[' | b'<' | b'(' if depth == 0 => break,
            b'{' | b'[' | b'<' | b'(' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            if matches!(byte, b' ' | b',') {
                break;
            }
            start = Some(index);
        }
    }
    start.filter(|start| is_type_start(&text[*start..]))
}

/// The type of what `line` puts in its register. `None` for an address, whose
/// type is next to its uses.
fn result_type(line: &str) -> Option<String> {
    let (operation, rest) = operation(line);
    let first = |text: &str| {
        // Flags and attributes can precede the type.
        let mut starts = std::iter::once(0).chain(text.match_indices(' ').map(|(at, _)| at + 1));
        let start = starts.find(|start| is_type_start(&text[*start..]))?;
        Some(type_at(&text[start..]).to_string())
    };
    match operation {
        "getelementptr" => None,
        "icmp" | "fcmp" => Some("i1".to_string()),
        "bitcast" | "ptrtoint" | "inttoptr" | "zext" | "sext" | "trunc" | "sitofp" | "uitofp"
        | "fptosi" | "fptoui" | "fpext" | "fptrunc" => {
            let (_, ty) = rest.rsplit_once(" to ")?;
            Some(type_at(ty).to_string())
        }
        "select" => first(split_parts(rest).get(1)?),
        "extractvalue" => {
            let parts = split_parts(rest);
            let mut ty = first(parts.first()?)?;
            for index in parts[1..]
                .iter()
                .map_while(|part| part.parse::<usize>().ok())
            {
                ty = part_type(&ty, index)?;
            }
            Some(ty)
        }
        _ => first(rest),
    }
}

/// The type of part `index` of a value of type `ty`.
pub(super) fn part_type(ty: &str, index: usize) -> Option<String> {
    let in_full = super::type_names::text_of(ty);
    let ty = in_full.as_deref().unwrap_or(ty);
    if let Some(fields) = ty.strip_prefix('{').and_then(|ty| ty.strip_suffix('}')) {
        return Some(split_parts(fields.trim()).get(index)?.to_string());
    }
    let (_, item) = ty.strip_prefix('[')?.strip_suffix(']')?.split_once(" x ")?;
    Some(item.to_string())
}

/// `text` cut at the commas that are not in brackets.
pub(super) fn split_parts(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0usize, 0);
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'{' | b'[' | b'<' | b'(' => depth += 1,
            b'}' | b']' | b'>' | b')' => depth -= 1,
            b',' if depth == 0 => {
                parts.push(text[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(body: &str, resume_label: &str) -> (String, Vec<String>) {
        let mut lines = body.lines().map(str::to_string).collect::<Vec<_>>();
        let storage = KeepStorage {
            llvm_ty: "%spill",
            ptr: "%spill_ptr",
            used: 2,
        };
        let types = keep_over_suspensions(
            &mut lines,
            &BTreeSet::from([resume_label]),
            "  %state = load i32, i32* %state_ptr",
            &storage,
        );
        (lines.join("\n"), types.expect("every type is known"))
    }

    #[test]
    fn registers_and_slots_that_outlive_a_suspension_move_to_the_frame() {
        let body = "\
entry:
  %kept_slot = alloca i64
  %own_slot = alloca i64
  %state = load i32, i32* %state_ptr
  switch i32 %state, label %start [
    i32 1, label %resume
  ]
start:
  %a = call { i64, i1 } @f(i64 1)
  %b = extractvalue { i64, i1 } %a, 1
  %p = getelementptr inbounds { i64, i1 }, { i64, i1 }* %heap, i32 0, i32 1
  %raw = bitcast i64* %kept_slot to i8*
  store i64 7, i64* %own_slot
  %c = load i64, i64* %own_slot
  store i64 %c, i64* %kept_slot
  br label %resume
resume:
  store i64 0, i64* %own_slot
  %d = load i64, i64* %own_slot
  %e = load i64, i64* %kept_slot
  store i1 %b, i1* %p
  ret i64 %d";
        let (text, types) = kept(body, "resume");
        assert_eq!(types, ["i64", "i1", "i1*"]);
        assert_eq!(
            text,
            "\
entry:
  %own_slot = alloca i64
  %kept_slot = getelementptr inbounds %spill, %spill* %spill_ptr, i32 0, i32 2
  %b.kept = getelementptr inbounds %spill, %spill* %spill_ptr, i32 0, i32 3
  %p.kept = getelementptr inbounds %spill, %spill* %spill_ptr, i32 0, i32 4
  %state = load i32, i32* %state_ptr
  switch i32 %state, label %start [
    i32 1, label %resume
  ]
start:
  %a = call { i64, i1 } @f(i64 1)
  %b = extractvalue { i64, i1 } %a, 1
  store i1 %b, i1* %b.kept
  %p = getelementptr inbounds { i64, i1 }, { i64, i1 }* %heap, i32 0, i32 1
  store i1* %p, i1** %p.kept
  %raw = bitcast i64* %kept_slot to i8*
  store i64 7, i64* %own_slot
  %c = load i64, i64* %own_slot
  store i64 %c, i64* %kept_slot
  br label %resume
resume:
  %b.in2 = load i1, i1* %b.kept
  %p.in2 = load i1*, i1** %p.kept
  store i64 0, i64* %own_slot
  %d = load i64, i64* %own_slot
  %e = load i64, i64* %kept_slot
  store i1 %b.in2, i1* %p.in2
  ret i64 %d"
        );
    }

    #[test]
    fn the_operand_of_a_phi_is_loaded_in_the_block_it_comes_from() {
        let body = "\
entry:
  %state = load i32, i32* %state_ptr
  switch i32 %state, label %start [
    i32 1, label %resume
  ]
start:
  %a = add nsw i64 %x, 1
  br label %resume
resume:
  %c = call i1 @g()
  br i1 %c, label %end, label %other
other:
  %o = call i64 @h()
  br label %end
end:
  %r = phi i64 [ %a, %resume ], [ %o, %other ]
  ret i64 %r";
        let (text, types) = kept(body, "resume");
        assert_eq!(types, ["i64"]);
        assert!(
            text.contains("resume:\n  %a.in2 = load i64, i64* %a.kept\n  %c = "),
            "{text}"
        );
        assert!(
            text.contains("%r = phi i64 [ %a.in2, %resume ], [ %o, %other ]"),
            "{text}"
        );
    }

    #[test]
    fn a_type_is_read_from_the_instruction() {
        for (line, ty) in [
            (
                "  %a = tail call fastcc { i8*, i64 } @f(i64 %x)",
                "{ i8*, i64 }",
            ),
            ("  %a = call i32 (i8*, ...) @printf(i8* %x)", "i32"),
            (
                "  %a = load i64 (i8*)*, i64 (i8*)** %x, !dbg !3",
                "i64 (i8*)*",
            ),
            (
                "  %a = select i1 %c, { i1, i8 } %x, { i1, i8 } %y",
                "{ i1, i8 }",
            ),
            (
                "  %a = extractvalue { i32, { i8*, [2 x i64] } } %x, 1, 1, !dbg !3",
                "[2 x i64]",
            ),
            (
                "  %a = insertvalue { i1, i64 } zeroinitializer, i64 %x, 1",
                "{ i1, i64 }",
            ),
            ("  %a = fcmp olt double %x, %y", "i1"),
            ("  %a = ptrtoint i8* %x to i64", "i64"),
        ] {
            assert_eq!(result_type(line).as_deref(), Some(ty), "{line}");
        }
    }
}
