//! What a function releases when a panic leaves it.
//!
//! The generator says where a function starts and stops to own something, with
//! comment lines in its text (see `own_value`). This pass runs over the finished
//! module, for a target that can unwind the stack. It follows the lines through
//! the blocks of a function, so it knows what the function owns at each call. A
//! call that a panic can leave becomes an `invoke` when the function owns
//! something there. Its landing pad releases that, the newest first, and the
//! panic goes on.
//!
//! Lists of owned places are nodes of a tree: a node is one place, and its parent
//! is the list without it. Every node has one block that releases its place and
//! goes on to the block of the parent. So the size of this code depends on the
//! number of places, not on the number of calls.
//!
//! The code for a panic is in blocks of its own. A run without a panic executes
//! the same instructions as without them.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};

const OWN: &str = "  ; own ";
const DISOWN: &str = "  ; disown ";

/// The personality of C code with cleanups. Every C toolchain has it.
const PERSONALITY: &str = "personality i32 (...)* @__gcc_personality_v0";
const PERSONALITY_DECL: &str = "declare i32 @__gcc_personality_v0(...)\n";

/// The function owns the value `repr` from here on. A panic calls
/// `release(ty repr)`.
pub(super) fn own_value(release: &str, ty: &str, repr: &str) -> String {
    own_call(repr, release, &format!("{ty} {repr}"))
}

/// The function owns what is in the slot `ptr` from here on. An empty slot is
/// zero, which `release` has to accept.
pub(super) fn own_slot(release: &str, ty: &str, ptr: &str) -> String {
    format!("{OWN}slot {ptr} @{release} {ty}")
}

/// The function has to call `release(operands)` from here on, also after a panic.
/// `place` stands for that in `disown`.
pub(super) fn own_call(place: &str, release: &str, operands: &str) -> String {
    format!("{OWN}call {place} @{release} {operands}")
}

/// The function does not own `place` any more: the register, slot or name of an
/// `own_value`, `own_slot` or `own_call`.
pub(super) fn disown(place: &str) -> String {
    format!("{DISOWN}{place}")
}

fn is_event(line: &str) -> bool {
    line.starts_with(OWN) || line.starts_with(DISOWN)
}

/// Adds the cleanup to all functions of a module, and tells LLVM which runtime
/// functions no panic can leave.
pub(super) fn add_cleanup(llvm_ir: &str) -> String {
    let lines: Vec<&str> = llvm_ir.lines().collect();
    let unwinding = Unwinding::of_module(&lines);
    let mut out = String::with_capacity(llvm_ir.len() + llvm_ir.len() / 4);
    let mut needs_personality = false;
    let mut rest = lines.as_slice();
    while let Some((line, after)) = rest.split_first() {
        if !is_definition(line) {
            push_line(&declaration(line), &mut out);
            rest = after;
            continue;
        }
        let end = rest.iter().position(|line| *line == "}");
        let (function, after) = rest.split_at(end.map_or(rest.len(), |end| end + 1));
        rest = after;
        match with_cleanup(function, &unwinding) {
            Some(lines) => {
                needs_personality = true;
                lines.iter().for_each(|line| push_line(line, &mut out));
            }
            None => function
                .iter()
                .filter(|line| !is_event(line))
                .for_each(|line| push_line(line, &mut out)),
        }
    }
    if needs_personality {
        out.push_str(PERSONALITY_DECL);
    }
    out
}

/// The module for a target where a panic ends the program.
pub(super) fn without_cleanup(llvm_ir: &str) -> String {
    let lines = llvm_ir.split_inclusive('\n');
    lines.filter(|line| !is_event(line)).collect()
}

/// Lets the runtime call `main`, so that a panic in the main thread has a place
/// where it ends.
pub(super) fn run_main_in_runtime(llvm_ir: &str) -> String {
    let Some((before, after)) = llvm_ir.split_once("\ndefine i32 @main(") else {
        return llvm_ir.to_string();
    };
    format!("{before}\ndefine internal i32 @main.program({after}")
        + "\ndeclare i32 @aic_rt_run_program(i32 (i32, i8**)*, i32, i8**)
define i32 @main(i32 %argc, i8** %argv) {
entry:
  %status = call i32 @aic_rt_run_program(i32 (i32, i8**)* @main.program, i32 %argc, i8** %argv)
  ret i32 %status
}
"
}

fn push_line(line: &str, out: &mut String) {
    out.push_str(line);
    out.push('\n');
}

/// The declaration of a runtime function gets the attribute `nounwind` when no
/// panic can leave it.
fn declaration(line: &str) -> Cow<'_, str> {
    let name = line
        .strip_prefix("declare ")
        .and_then(|rest| rest.split_once(" @")?.1.split_once('('));
    match name {
        Some((name, _))
            if name.starts_with("aic_rt_") && runtime_effect(name) == Effect::Returns =>
        {
            format!("{line} nounwind").into()
        }
        _ => line.into(),
    }
}

/// How a panic can leave a function of the runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    /// It panics itself, or runs code of the program that it finds in a value.
    Unwinds,
    /// It runs the routines in its operands, or in records that they name.
    RunsOperands,
    /// Not at all.
    Returns,
}

/// The test `the_table_of_runtime_functions_is_complete` compares this with the
/// C source.
fn runtime_effect(name: &str) -> Effect {
    let Some(name) = name.strip_prefix("aic_rt_") else {
        return Effect::Returns;
    };
    if PANICS.contains(&name) || RUNS_CODE.contains(&name) {
        Effect::Unwinds
    } else if RUNS_OPERANDS.contains(&name) {
        Effect::RunsOperands
    } else {
        Effect::Returns
    }
}

/// Runtime functions that panic, for example for an index outside of a string.
const PANICS: &[&str] = &[
    "bytes_from_byte_values",
    "bytes_from_u8_values",
    "char_from_chars",
    "checked_panic",
    "conc_tl_get",
    "json_path",
    "json_read_variant",
    "json_text_float",
    "json_text_string",
    "json_text_value",
    "panic",
    "string_byte_substring",
    "string_bytes_to_string_lossy",
    "string_float_to_exponent",
    "string_float_to_fixed",
    "string_float_to_precision",
    "string_format",
    "string_join",
    "string_next_part",
    "string_repeat",
    "string_replace",
    "string_split",
    "string_substring",
    "string_to_lower",
    "string_to_upper",
    "string_trim",
    "string_trim_end",
    "string_trim_start",
    "text_add",
    "text_add_char",
    "text_add_float",
    "text_add_int",
    "text_add_quoted",
];

/// Runtime functions that run a `drop` method, a poll function or a closure that
/// they find in a value.
const RUNS_CODE: &[&str] = &[
    "async_drive",
    "async_drop",
    "async_hand_over",
    "async_poll_once",
    "box_contents_hand_over",
    "box_hand_over",
    "box_release",
    "conc_arc_get",
    "conc_arc_get_value",
    "conc_arc_new",
    "conc_arc_new_value",
    "conc_arc_release",
    "conc_close_channel",
    "conc_guard_end",
    "conc_join",
    "conc_join_poll",
    "conc_join_timeout",
    "conc_join_value",
    "conc_mutex_close",
    "conc_mutex_end",
    "conc_mutex_lock",
    "conc_payload_drop",
    "conc_payload_store_value",
    "conc_payload_take_value",
    "conc_receiver_end",
    "conc_recv_value",
    "conc_rwlock_close",
    "conc_rwlock_end",
    "conc_rwlock_read",
    "conc_rwlock_write_lock",
    "conc_scope_close",
    "conc_scope_join_all",
    "conc_scope_spawn_fn",
    "conc_send_value",
    "conc_sender_end",
    "conc_spawn_fn",
    "conc_spawn_fn_named",
    "conc_spawn_fn_stack",
    "conc_task_end",
    "conc_tl_end",
    "conc_tl_fork",
    "conc_tl_new",
    "conc_tl_set",
    "conc_wait_any",
    "conc_wait_pair",
    "env_set_args",
    "fs_async_spawn",
    "handle_detach",
    "handle_release",
    "map_hand_over",
    "run_program",
];

/// Runtime functions that only run routines from their operands.
const RUNS_OPERANDS: &[&str] = &[
    "eq_step",
    "handle_close",
    "handle_end",
    "map_clear",
    "map_close",
    "map_contains",
    "map_get",
    "map_insert",
    "map_items",
    "map_peek",
    "map_put_back",
    "map_remove",
    "map_take",
    "regex_find_all",
    "release",
    "string_append",
    "string_append_format",
    "vec_append",
    "vec_clear",
    "vec_clone",
    "vec_element_marked",
    "vec_element_mut",
    "vec_hand_over",
    "vec_insert",
    "vec_pop",
    "vec_push_counted",
    "vec_push_checked",
    "vec_release",
    "vec_remove_at",
    "vec_reserve",
    "vec_reverse",
    "vec_set",
    "vec_shrink_to_fit",
    "vec_slots_release",
    "vec_swap_remove",
    "vec_take_at",
    "vec_try_reserve",
];

/// Which calls of a module a panic can leave.
struct Unwinding<'m> {
    functions: HashSet<&'m str>,
    /// The names of functions in each global.
    records: HashMap<&'m str, Vec<&'m str>>,
}

impl<'m> Unwinding<'m> {
    fn of_module(lines: &[&'m str]) -> Self {
        let mut unwinding = Self {
            functions: HashSet::new(),
            records: lines
                .iter()
                .filter_map(|line| {
                    let (name, value) = line.strip_prefix('@')?.split_once(" = ")?;
                    Some((name, names_in(value).collect()))
                })
                .collect(),
        };
        // For each function, the functions of the module that call it.
        let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut left = Vec::new();
        let mut current = "";
        for &line in lines {
            if is_definition(line) {
                current = names_in(line).next().unwrap_or_default();
                continue;
            }
            let Some(call) = Call::of(line) else {
                continue;
            };
            match unwinding.reaches(&call) {
                None => left.push(current),
                Some(callees) => {
                    for callee in callees {
                        callers.entry(callee).or_default().push(current);
                    }
                }
            }
        }
        while let Some(name) = left.pop() {
            if unwinding.functions.insert(name) {
                left.extend(callers.get(name).into_iter().flatten());
            }
        }
        unwinding
    }

    /// The functions of the module that `call` can run, or `None` when a panic
    /// can leave the call whatever they do.
    fn reaches(&self, call: &Call<'m>) -> Option<Vec<&'m str>> {
        if call.returns {
            return Some(Vec::new());
        }
        let callee = call.callee?;
        match runtime_effect(callee) {
            Effect::Unwinds => None,
            Effect::RunsOperands => {
                let mut functions = Vec::new();
                for name in names_in(call.operands) {
                    match self.records.get(name) {
                        Some(names) => functions.extend(names),
                        None => functions.push(name),
                    }
                }
                Some(functions)
            }
            Effect::Returns => Some(vec![callee]),
        }
    }

    /// Whether a panic can leave `call`.
    fn leaves(&self, call: &Call<'m>) -> bool {
        self.reaches(call)
            .is_none_or(|names| names.iter().any(|name| self.functions.contains(name)))
    }
}

fn is_definition(line: &str) -> bool {
    line.starts_with("define ")
}

/// The names after each `@`.
fn names_in(text: &str) -> impl Iterator<Item = &str> {
    text.split('@').skip(1).map(|rest| {
        let end = rest.find(|c: char| !is_name_char(c));
        &rest[..end.unwrap_or(rest.len())]
    })
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$' | '-')
}

/// `  [%r = ]call <type> <callee>(<operands>)[ <attributes>][, <metadata>]`.
struct Call<'l> {
    /// `None` for a call through a pointer.
    callee: Option<&'l str>,
    operands: &'l str,
    /// No panic leaves this call.
    returns: bool,
}

impl<'l> Call<'l> {
    fn of(line: &'l str) -> Option<Self> {
        let call = line.strip_prefix("  ")?;
        let call = match call.strip_prefix('%') {
            Some(result) => result.split_once(" = ")?.1,
            None => call,
        };
        // A tail call has nothing to release, so `musttail call` is no call here.
        let call = call.strip_prefix("call ")?;
        let (start, open) = callee_of(call)?;
        let close = open + closing_paren(&call[open..])?;
        let callee = call[start..open].strip_prefix('@');
        let attributes = call[close + 1..].split(',').next().unwrap_or_default();
        Some(Self {
            callee,
            operands: &call[open + 1..close],
            returns: attributes.contains("nounwind")
                || callee.is_some_and(|callee| callee.starts_with("llvm.")),
        })
    }
}

/// The start and the end of the name or register in front of the operands. The
/// type before it can have parentheses and names as well.
fn callee_of(call: &str) -> Option<(usize, usize)> {
    let mut depth = 0;
    let mut start = None;
    for (index, c) in call.char_indices() {
        match c {
            '(' if depth == 0 && start.is_some() => return Some((start?, index)),
            '(' | '{' | '[' | '<' => depth += 1,
            ')' | '}' | ']' | '>' => depth -= 1,
            '@' | '%' if depth == 0 => start = Some(index),
            _ if !is_name_char(c) => start = None,
            _ => {}
        }
    }
    None
}

/// The place of the parenthesis that closes the first one of `text`.
fn closing_paren(text: &str) -> Option<usize> {
    let mut depth = 0;
    let mut in_string = false;
    for (index, c) in text.char_indices() {
        match c {
            '"' => in_string = !in_string,
            _ if in_string => {}
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// Something that the function has to release.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Item<'l> {
    place: &'l str,
    release: &'l str,
    /// The operands of `release`, or the type of its operand in the slot `place`.
    operands: &'l str,
    is_slot: bool,
}

impl<'l> Item<'l> {
    fn of(line: &'l str) -> Option<Self> {
        let (kind, rest) = line.strip_prefix(OWN)?.split_once(' ')?;
        let (place, rest) = rest.split_once(' ')?;
        // The `@` makes it a use of the function for `reach`.
        let (release, operands) = rest.strip_prefix('@')?.split_once(' ')?;
        Some(Self {
            place,
            release,
            operands,
            is_slot: kind == "slot",
        })
    }
}

/// A list of owned places: the node of the newest one, `EMPTY` for no place.
type Owned = usize;

const EMPTY: Owned = 0;

/// All lists of owned places that a function has somewhere.
struct OwnedLists<'l> {
    /// The newest place of each list, and the list without it.
    nodes: Vec<(Owned, Option<Item<'l>>)>,
    known: HashMap<(Owned, Item<'l>), Owned>,
}

impl<'l> OwnedLists<'l> {
    fn new() -> Self {
        Self {
            nodes: vec![(EMPTY, None)],
            known: HashMap::new(),
        }
    }

    fn with(&mut self, list: Owned, item: Item<'l>) -> Owned {
        *self.known.entry((list, item)).or_insert_with(|| {
            self.nodes.push((list, Some(item)));
            self.nodes.len() - 1
        })
    }

    fn with_all(&mut self, list: Owned, items: impl IntoIterator<Item = Item<'l>>) -> Owned {
        items
            .into_iter()
            .fold(list, |list, item| self.with(list, item))
    }

    /// `list` without the newest entry for `place`.
    fn without(&mut self, list: Owned, place: &str) -> Owned {
        let mut newer = Vec::new();
        let mut current = list;
        while let (parent, Some(item)) = self.nodes[current] {
            if item.place == place {
                return self.with_all(parent, newer.into_iter().rev());
            }
            newer.push(item);
            current = parent;
        }
        list
    }

    /// The places of `list`, the oldest first.
    fn items(&self, list: Owned) -> Vec<Item<'l>> {
        let mut items = Vec::new();
        let mut current = list;
        while let (parent, Some(item)) = self.nodes[current] {
            items.push(item);
            current = parent;
        }
        items.reverse();
        items
    }

    /// What the function owns whichever of two ways it came. A place that only
    /// one of them has is an empty slot, or a value that nobody uses.
    fn common(&mut self, left: Owned, right: Owned) -> Owned {
        if left == right {
            return left;
        }
        let mut other = self.items(right);
        let mut both = self.items(left);
        both.retain(|item| {
            let position = other.iter().position(|candidate| candidate == item);
            position.map(|position| other.remove(position)).is_some()
        });
        self.with_all(EMPTY, both)
    }

    fn after(&mut self, list: Owned, event: &'l str) -> Owned {
        match (Item::of(event), event.strip_prefix(DISOWN)) {
            (Some(item), _) => self.with(list, item),
            (None, Some(place)) => self.without(list, place),
            (None, None) => list,
        }
    }
}

struct Block<'f, 'l> {
    label: &'l str,
    lines: &'f [&'l str],
    /// What the function owns at the start. `None` while no way leads here.
    owned: Option<Owned>,
}

/// The blocks of a function without its first and last line. The code after the
/// end of a block has no way to it.
fn blocks_of<'f, 'l>(body: &'f [&'l str]) -> Vec<Block<'f, 'l>> {
    let mut starts = vec![0];
    for (index, line) in body.iter().enumerate().skip(1) {
        if label_of(line).is_some() {
            starts.push(index);
        }
    }
    let ends = starts.iter().skip(1).copied().chain([body.len()]);
    let mut blocks: Vec<Block> = starts
        .iter()
        .zip(ends)
        .map(|(&start, end)| Block {
            label: body
                .get(start)
                .and_then(|line| label_of(line))
                .unwrap_or_default(),
            lines: &body[start..end],
            owned: None,
        })
        .collect();
    blocks[0].owned = Some(EMPTY);
    blocks
}

fn label_of(line: &str) -> Option<&str> {
    let label = line.strip_suffix(':')?;
    (!label.starts_with(' ')).then_some(label)
}

/// The labels that the lines of a terminator lead to.
fn targets_of(line: &str) -> impl Iterator<Item = &str> {
    let is_jump = line.starts_with("  br ") || line.starts_with("  switch ");
    // A line of a `switch`: `    i32 1, label %variant_1`.
    let is_jump = is_jump || line.starts_with("    ");
    let line = if is_jump { line } else { "" };
    line.split("label %").skip(1).map(|rest| {
        let end = rest.find(|c: char| !is_name_char(c));
        &rest[..end.unwrap_or(rest.len())]
    })
}

/// Finds out what the function owns at the start of each block.
fn follow<'l>(blocks: &mut [Block<'_, 'l>], lists: &mut OwnedLists<'l>) {
    let by_label: HashMap<&str, usize> = blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (block.label, index))
        .collect();
    let mut left = BTreeSet::from([0]);
    while let Some(index) = left.pop_first() {
        let Some(mut owned) = blocks[index].owned else {
            continue;
        };
        for &line in blocks[index].lines {
            if is_event(line) {
                owned = lists.after(owned, line);
                continue;
            }
            for target in targets_of(line).filter_map(|label| by_label.get(label)) {
                let known = blocks[*target].owned;
                let common = known.map_or(owned, |known| lists.common(known, owned));
                if known != Some(common) {
                    blocks[*target].owned = Some(common);
                    left.insert(*target);
                }
            }
        }
    }
}

/// The function `lines` with its cleanup, or `None` when it needs none.
fn with_cleanup<'l>(lines: &[&'l str], unwinding: &Unwinding<'l>) -> Option<Vec<String>> {
    if !lines.iter().any(|line| line.starts_with(OWN)) {
        return None;
    }
    let (&head, body) = lines.split_first()?;
    let (_, body) = body.split_last()?;
    let mut lists = OwnedLists::new();
    let mut blocks = blocks_of(body);
    follow(&mut blocks, &mut lists);

    let has_label = body.first().is_some_and(|line| label_of(line).is_some());
    let mut out = vec![with_personality(head)];
    let mut pads = BTreeSet::new();
    // The new label of the block that ends where the labelled one did.
    let mut ends: HashMap<&str, String> = HashMap::new();
    let mut calls = 0;
    for block in &blocks {
        let mut owned = block.owned.unwrap_or(EMPTY);
        for &line in block.lines {
            if is_event(line) {
                owned = lists.after(owned, line);
                continue;
            }
            let leaves =
                owned != EMPTY && Call::of(line).is_some_and(|call| unwinding.leaves(&call));
            if !leaves {
                out.push(line.to_string());
                continue;
            }
            let next = format!("unwind.next{calls}");
            calls += 1;
            pads.insert(owned);
            let (call, metadata) = split_metadata(line);
            // LLVM makes one `invoke` of all panics with the same pad. Their
            // operands then take registers from the code around them, and loops
            // without a panic get slower.
            let panics = [Some("aic_rt_panic"), Some("aic_rt_checked_panic")];
            let merges = Call::of(line).is_none_or(|call| !panics.contains(&call.callee));
            out.push(format!(
                "{}{} to label %{next} unwind label %unwind.pad{owned}{metadata}",
                call.replacen("call ", "invoke ", 1),
                if merges { "" } else { " nomerge" }
            ));
            out.push(format!("{next}:"));
            ends.insert(block.label, next);
        }
    }
    if pads.is_empty() {
        return None;
    }
    for line in &mut out {
        if line.contains(" = phi ") {
            *line = with_new_labels(line, &ends);
        }
    }
    out.insert(
        1 + usize::from(has_label),
        "  %unwind.panic = alloca { i8*, i32 }".to_string(),
    );
    // The end of the function, in a build with debug information. Its calls need
    // a place there, see `debug_info`.
    let place = out.iter().rev().find_map(|line| {
        let (_, place) = line.split_once(", !dbg !")?;
        Some(format!(", !dbg !{place}"))
    });
    push_cleanup(&lists, &pads, &place.unwrap_or_default(), &mut out);
    out.push("}".to_string());
    Some(out)
}

/// The landing pads for the lists `pads`, and the blocks that release each
/// place in them. `debug` follows each call.
fn push_cleanup(
    lists: &OwnedLists<'_>,
    pads: &BTreeSet<Owned>,
    debug: &str,
    out: &mut Vec<String>,
) {
    let mut nodes = BTreeSet::new();
    for &pad in pads {
        out.extend([
            format!("unwind.pad{pad}:"),
            format!("  %unwind.value{pad} = landingpad {{ i8*, i32 }} cleanup"),
            format!("  store {{ i8*, i32 }} %unwind.value{pad}, {{ i8*, i32 }}* %unwind.panic"),
            format!("  br label %unwind.release{pad}"),
        ]);
        let mut node = pad;
        while node != EMPTY && nodes.insert(node) {
            node = lists.nodes[node].0;
        }
    }
    for node in nodes {
        let (parent, item) = lists.nodes[node];
        let Some(item) = item else {
            continue;
        };
        out.push(format!("unwind.release{node}:"));
        let Item {
            place,
            release,
            operands,
            is_slot,
        } = item;
        if is_slot {
            let ty = operands;
            out.push(format!("  %unwind.held{node} = load {ty}, {ty}* {place}"));
            out.push(format!(
                "  call void @{release}({ty} %unwind.held{node}){debug}"
            ));
        } else {
            out.push(format!("  call void @{release}({operands}){debug}"));
        }
        out.push(format!("  br label %unwind.release{parent}"));
    }
    out.extend([
        format!("unwind.release{EMPTY}:"),
        "  %unwind.rest = load { i8*, i32 }, { i8*, i32 }* %unwind.panic".to_string(),
        "  resume { i8*, i32 } %unwind.rest".to_string(),
    ]);
}

/// A call without its metadata, and the metadata.
fn split_metadata(line: &str) -> (&str, &str) {
    line.find(", !").map_or((line, ""), |at| line.split_at(at))
}

fn with_personality(head: &str) -> String {
    let at = head.rfind(" !dbg ").or_else(|| head.rfind(" {"));
    let (signature, rest) = head.split_at(at.unwrap_or(head.len()));
    format!("{signature} {PERSONALITY}{rest}")
}

/// A `phi` for the blocks that ended with another label.
fn with_new_labels(line: &str, ends: &HashMap<&str, String>) -> String {
    let mut parts = line.split(" ]");
    let mut out = parts.next().unwrap_or_default().to_string();
    let rename = |out: &mut String| {
        if let Some(at) = out.rfind(", %") {
            if let Some(end) = ends.get(&out[at + 3..]) {
                out.truncate(at + 3);
                out.push_str(end);
            }
        }
    };
    for part in parts {
        rename(&mut out);
        out.push_str(" ]");
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A function that owns `%a` and then calls `call`.
    fn with_call(call: &str) -> String {
        format!(
            "define void @f(i8* %a) {{\nentry:\n{}\n  {call}\n{}\n  ret void\n}}",
            own_value("free", "i8*", "%a"),
            disown("%a")
        )
    }

    #[test]
    fn a_call_that_a_panic_can_leave_gets_a_landing_pad() {
        let text = [
            "define i64 @f(i8* %a) !dbg !4 {",
            "entry:",
            &own_value("free", "i8*", "%a"),
            "  %slot = alloca { i8*, i64 }",
            &own_slot("end", "{ i8*, i64 }", "%slot"),
            "  %x = call i64 @g(i8* %a), !dbg !7",
            &disown("%slot"),
            "  call void @g2()",
            &disown("%a"),
            "  %y = call i64 @g(i8* %a)",
            "  ret i64 %x",
            "}",
            "define i64 @g(i8* %a) {",
            "entry:",
            "  call void @aic_rt_panic(i8* null, i64 0, i64 0, i64 1, i64 1, i8* null)",
            "  unreachable",
            "}",
            "define void @g2() {",
            "entry:",
            "  %r = call i64 @g(i8* null)",
            "  ret void",
            "}",
        ];
        let result = add_cleanup(&text.join("\n"));
        let function = result.split("\ndefine").next().unwrap_or_default();
        assert_eq!(
            function,
            "\
define i64 @f(i8* %a) personality i32 (...)* @__gcc_personality_v0 !dbg !4 {
entry:
  %unwind.panic = alloca { i8*, i32 }
  %slot = alloca { i8*, i64 }
  %x = invoke i64 @g(i8* %a) to label %unwind.next0 unwind label %unwind.pad2, !dbg !7
unwind.next0:
  invoke void @g2() to label %unwind.next1 unwind label %unwind.pad1
unwind.next1:
  %y = call i64 @g(i8* %a)
  ret i64 %x
unwind.pad1:
  %unwind.value1 = landingpad { i8*, i32 } cleanup
  store { i8*, i32 } %unwind.value1, { i8*, i32 }* %unwind.panic
  br label %unwind.release1
unwind.pad2:
  %unwind.value2 = landingpad { i8*, i32 } cleanup
  store { i8*, i32 } %unwind.value2, { i8*, i32 }* %unwind.panic
  br label %unwind.release2
unwind.release1:
  call void @free(i8* %a), !dbg !7
  br label %unwind.release0
unwind.release2:
  %unwind.held2 = load { i8*, i64 }, { i8*, i64 }* %slot
  call void @end({ i8*, i64 } %unwind.held2), !dbg !7
  br label %unwind.release1
unwind.release0:
  %unwind.rest = load { i8*, i32 }, { i8*, i32 }* %unwind.panic
  resume { i8*, i32 } %unwind.rest
}"
        );
    }

    #[test]
    fn a_call_that_no_panic_leaves_stays_as_it_is() {
        let ops = "@ops = private constant { void (i8*)* } { void (i8*)* @end }";
        let end = "define void @end(i8* %a) {\nentry:\n  ret void\n}\n";
        for call in [
            "call void @puts(i8* %a)",
            "call void @end(i8* %a)",
            "call void %fn({ i8*, i64 } %b) nounwind",
            "musttail call void @aic_rt_panic(i8* %a)",
            "%p = call { i64, i1 } @llvm.sadd.with.overflow.i64(i64 1, i64 2)",
            "call void @aic_rt_release(i8* %a, void (i8*)* null)",
            "call void @aic_rt_vec_release(i8* %a, i8* bitcast ({ void (i8*)* }* @ops to i8*))",
        ] {
            let text = format!("{ops}\n{end}{}\n", with_call(call));
            let expected = text.split_inclusive('\n').filter(|line| !is_event(line));
            let expected: String = expected.collect();
            assert_eq!(add_cleanup(&text), expected, "{call}");
        }
    }

    #[test]
    fn a_routine_in_an_operand_can_let_a_panic_out() {
        let ops = "@ops = private constant { void (i8*)* } { void (i8*)* @end }";
        let end = "define void @end(i8* %a) {\nentry:\n  call void %a(i8* null)\n  ret void\n}\n";
        for call in [
            "call { i8*, i64 } (i8*, ...) %fn(i8* %a)",
            "call void @end(i8* %a)",
            "call void @aic_rt_box_release(i8* %a)",
            "call void @aic_rt_release(i8* %a, void (i8*)* @end)",
            "call void @aic_rt_vec_release(i8* %a, i8* bitcast ({ void (i8*)* }* @ops to i8*))",
        ] {
            let result = add_cleanup(&format!("{ops}\n{end}{}", with_call(call)));
            assert!(result.contains("  invoke "), "{call}: {result}");
        }
    }

    #[test]
    fn llvm_keeps_the_panics_of_a_function_apart() {
        let panics = add_cleanup(&with_call("call void @aic_rt_panic(i8* null), !dbg !7"));
        let expected = "  invoke void @aic_rt_panic(i8* null) nomerge to label %unwind.next0 \
                        unwind label %unwind.pad1, !dbg !7\n";
        assert!(panics.contains(expected), "{panics}");
    }

    #[test]
    fn a_function_owns_what_all_ways_to_a_block_have() {
        let text = [
            "define void @f(i8* %a, i1 %c) {",
            "entry:",
            &own_value("free", "i8*", "%a"),
            "  br label %loop",
            "loop:",
            "  %i = phi i64 [ 0, %entry ], [ %next, %then ]",
            "  switch i1 %c, label %else [",
            "    i1 1, label %then",
            "  ]",
            "then:",
            "  %b = call i8* %new()",
            &own_value("free", "i8*", "%b"),
            "  %next = call i64 %work(i8* %b)",
            &disown("%b"),
            "  br label %loop",
            "else:",
            &own_call("leave", "leave", ""),
            "  call void %work2()",
            "  ret void",
            "}",
        ];
        let result = add_cleanup(&text.join("\n"));
        let has = |line: &str| assert!(result.contains(line), "no `{line}` in\n{result}");
        has("[ 0, %entry ], [ %next, %unwind.next1 ]");
        has("  %b = invoke i8* %new() to label %unwind.next0 unwind label %unwind.pad1");
        has("  %next = invoke i64 %work(i8* %b) to label %unwind.next1 unwind label %unwind.pad2");
        has("  invoke void %work2() to label %unwind.next2 unwind label %unwind.pad3");
        has("unwind.release3:\n  call void @leave()\n  br label %unwind.release1");
        assert!(!result.contains("unwind.pad4"));
    }

    #[test]
    fn a_runtime_function_without_a_panic_is_declared_so() {
        let quiet = "declare void @aic_rt_retain(i8*)";
        assert_eq!(declaration(quiet), format!("{quiet} nounwind"));
        for line in [
            "declare void @aic_rt_panic(i8*, i64, i64, i64, i64, i8*)",
            "declare void @aic_rt_release(i8*, void (i8*)*)",
            "declare i32 @user_function(i32)",
        ] {
            assert_eq!(declaration(line), line);
        }
    }

    /// A function of the C runtime: whether other files can call it, and the
    /// words and signs of its head and its body.
    #[derive(Default)]
    struct CFunction<'s> {
        is_public: bool,
        tokens: Vec<&'s str>,
    }

    /// `source` without comments, strings and lines of the preprocessor.
    fn code_only(source: &str) -> String {
        let mut code = String::new();
        let mut rest = source;
        while let Some(c) = rest.chars().next() {
            let length = if rest.starts_with("/*") {
                rest.find("*/").map_or(rest.len(), |end| end + 2)
            } else if rest.starts_with("//") {
                rest.find('\n').unwrap_or(rest.len())
            } else if c == '"' || c == '\'' {
                let mut is_escaped = false;
                let end = rest[1..].find(|next: char| {
                    let ends = next == c && !is_escaped;
                    is_escaped = next == '\\' && !is_escaped;
                    ends
                });
                end.map_or(rest.len(), |end| end + 2)
            } else {
                code.push(c);
                c.len_utf8()
            };
            rest = &rest[length..];
        }
        let mut continues = false;
        let lines = code.lines().map(|line| {
            let skip = continues || line.trim_start().starts_with('#');
            continues = skip && line.ends_with('\\');
            if skip {
                ""
            } else {
                line
            }
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    fn is_word(token: &str) -> bool {
        token.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
    }

    fn tokens_of(code: &str) -> Vec<&str> {
        let mut tokens = Vec::new();
        let mut rest = code.trim_start();
        while !rest.is_empty() {
            let word = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            let length = match word {
                Some(0) if rest.starts_with("->") => 2,
                Some(0) => rest.chars().next().map_or(1, char::len_utf8),
                Some(length) => length,
                None => rest.len(),
            };
            tokens.push(&rest[..length]);
            rest = rest[length..].trim_start();
        }
        tokens
    }

    /// The functions of the runtime. A function starts in the first column and
    /// ends with a brace there. The variants for two systems count as one.
    fn c_functions(code: &str) -> BTreeMap<&str, CFunction<'_>> {
        let mut functions: BTreeMap<&str, CFunction> = BTreeMap::new();
        let mut head = Vec::new();
        let mut current = None;
        let mut in_block = false;
        for line in code.lines() {
            let tokens = tokens_of(line);
            if in_block {
                if line.starts_with('}') {
                    (in_block, current) = (false, None);
                } else if let Some(name) = current {
                    let function = functions.entry(name).or_default();
                    function.tokens.extend(tokens);
                }
                continue;
            }
            head.extend(tokens);
            match head.last() {
                Some(&"{") => in_block = true,
                Some(&";") => {
                    head.clear();
                    continue;
                }
                _ => continue,
            }
            let head = std::mem::take(&mut head);
            let is_function = head[0] != "typedef" && !head.contains(&"=");
            let name = head
                .windows(2)
                .find(|pair| is_word(pair[0]) && pair[1] == "(" && pair[0] != "__attribute__");
            current = name.filter(|_| is_function).map(|pair| pair[0]);
            if let Some(name) = current {
                let function = functions.entry(name).or_default();
                function.is_public = !head.contains(&"static");
                function.tokens.extend(head);
            }
        }
        functions
    }

    /// Whether the function calls through a pointer that a value or the program
    /// has given to it.
    fn calls_pointer(tokens: &[&str]) -> bool {
        let is_pointer_type = |token: &str| {
            let kinds = ["EntryFn", "ReleaseFn", "EqFn", "CloseFn"];
            token.starts_with("Aic") && kinds.iter().any(|kind| token.contains(kind))
        };
        let mut pointers = vec!["poll_fn"];
        for window in tokens.windows(2) {
            if is_pointer_type(window[0]) && is_word(window[1]) {
                pointers.push(window[1]);
            }
        }
        if tokens.contains(&"AIC_RT_OWN_ELEM") {
            return true;
        }
        // These routines only count references and copy handles.
        let is_quiet = |name: &str| matches!(name, "retain" | "hold" | "hand_over" | "share");
        tokens.windows(3).any(|window| {
            let [before, name, after] = [window[0], window[1], window[2]];
            is_word(name)
                && !is_quiet(name)
                && after == "("
                && (before == "->" || (pointers.contains(&name) && before != "*"))
        })
    }

    /// `seeds` and all functions that call one of them.
    fn callers_of<'s>(
        functions: &BTreeMap<&'s str, CFunction<'s>>,
        seeds: impl Iterator<Item = &'s str>,
    ) -> BTreeSet<&'s str> {
        let mut found: BTreeSet<&str> = seeds.collect();
        loop {
            let callers: Vec<&str> = functions
                .iter()
                .filter(|(name, _)| !found.contains(*name))
                .filter(|(_, function)| function.tokens.iter().any(|token| found.contains(token)))
                .map(|(name, _)| *name)
                .collect();
            if callers.is_empty() {
                return found;
            }
            found.extend(callers);
        }
    }

    /// What the tables say wrong about the runtime with the source `source`.
    fn wrong_entries(source: &str) -> Vec<String> {
        let code = code_only(source);
        let functions = c_functions(&code);
        assert!(functions.len() > 1000, "{}", functions.len());
        let panics = callers_of(&functions, ["aic_rt_panic"].into_iter());
        let pointers = functions
            .iter()
            .filter(|(_, function)| calls_pointer(&function.tokens))
            .map(|(name, _)| *name);
        let runs_code = callers_of(&functions, pointers);
        for name in PANICS.iter().chain(RUNS_CODE).chain(RUNS_OPERANDS) {
            let function = functions.get(format!("aic_rt_{name}").as_str());
            assert!(
                function.is_some_and(|function| function.is_public),
                "{name}"
            );
        }
        let mut wrong = Vec::new();
        for (name, function) in &functions {
            let Some(short) = name.strip_prefix("aic_rt_").filter(|_| function.is_public) else {
                continue;
            };
            let is_listed = match (panics.contains(name), runs_code.contains(name)) {
                (true, _) => PANICS.contains(&short),
                (false, true) => RUNS_CODE.contains(&short) || RUNS_OPERANDS.contains(&short),
                (false, false) => runtime_effect(name) == Effect::Returns,
            };
            if !is_listed {
                let effect = if panics.contains(name) {
                    "panics"
                } else if runs_code.contains(name) {
                    "runs code"
                } else {
                    "does neither"
                };
                wrong.push(format!("{name} {effect}"));
            }
        }
        wrong
    }

    #[test]
    fn the_table_of_runtime_functions_is_complete() {
        let wrong = wrong_entries(super::super::runtime::runtime_c_source());
        assert!(
            wrong.is_empty(),
            "correct the tables in unwind.rs:\n{}",
            wrong.join("\n")
        );
    }

    #[test]
    fn a_new_runtime_function_has_to_be_in_the_table() {
        let source = super::super::runtime::runtime_c_source();
        for (body, expected) in [
            (
                "aic_rt_panic(text, len, len, 1, 1, NULL);",
                Some("aic_rt_planted panics"),
            ),
            ("ops->release(slot);", Some("aic_rt_planted runs code")),
            (
                "aic_rt_planted_helper(ops, slot);",
                Some("aic_rt_planted runs code"),
            ),
            ("aic_rt_retain(slot); /* aic_rt_panic() */", None),
        ] {
            let planted = format!(
                "{source}
static void aic_rt_planted_helper(const AicRtElemOps* ops, void* slot) {{
    aic_rt_vec_elem_release(ops, slot);
}}

void aic_rt_planted(const AicRtElemOps* ops, void* slot, const char* text, long len) {{
    {body}
}}
"
            );
            let expected: Vec<&str> = expected.into_iter().collect();
            assert_eq!(wrong_entries(&planted), expected, "{body}");
        }
    }
}
