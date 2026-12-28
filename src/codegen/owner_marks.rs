//! A local list remembers that its buffer has no other owner.
//!
//! A write `v[i] = x` asks first whether another value shares the buffer. In a loop,
//! the slow way behind the question stays next to each write, so LLVM has to load the
//! parts of the list again after it. This pass gives such a local a mark in a stack
//! slot of its own. A write that finds the buffer with one owner sets the mark, and the
//! next writes do not ask while it is set.
//!
//! Only a local list that is written in a loop gets a mark. The pass follows its value
//! through the finished code of one function: registers, other stack slots, parts of
//! structs and the addresses of all of them. The mark goes away at
//!
//! - each store to the local, also through a reference to it,
//! - each call that gets the value, a part of it or the address of a place with it. Only
//!   a call can add an owner: the generated code counts nothing outside of its helpers,
//! - each store of the value outside of the stack. What is there counts as an owner, so
//!   the pass follows it no further. Only stack slots have values that nobody counts.
//!
//! When the function uses the value in a way that the pass does not know, the local gets
//! no mark, and each write asks.
//!
//! When nothing in a loop ends the mark, only the first turn has to ask. LLVM moves this turn
//! in front of the loop when it sees that the mark is set after it. So the mark is set once
//! more behind the check of the index, where all ways of a write meet (`checked_label`). A
//! loop without a turn and a turn without a write ask nothing, as before.
//!
//! `list = list.push(x)` in a loop gets a second mark, `%room`. It says more: the buffer has one
//! owner, it ends where the list ends, and the runtime has no note on it. Then `push` only looks
//! whether there is room. This mark goes away at the same places, but not at the push itself
//! (`steps_of_push`). Another write keeps it, because a write in a buffer with one owner changes
//! none of the three. The slow way of a push leaves no mark, because the runtime can add an element
//! to a buffer that has a second owner. The next push asks and sets the mark again.
//! A build that counts or checks memory sends each push to the runtime, which checks the mark there.

use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The first part of the name of a function for a write, see `vec_own_element_fn`.
const OWN_ELEMENT: &str = "@aic_mem_vec_own_";
/// The same for the function that also reads and sets a mark.
const MARKED_ELEMENT: &str = "@aic_mem_vec_marked_";
/// The first part of the name of a function for a push, see `vec_push_fn`.
const PUSH_ELEMENT: &str = "@aic_mem_vec_push_";
/// The same for the function that also reads and sets a mark.
const MARKED_PUSH: &str = "@aic_mem_vec_marked_push_";
/// Reads an element, and keeps nothing of the list.
const READ_ELEMENT: &str = "@aic_mem_vec_read_";
/// Only for debuggers.
const DEBUG_CALL: &str = "@llvm.dbg.";

const LIST_TYPE: &str = "{ i64, i64, i64 }";

/// The steps of `list = list.push(x)`. A name behind `$` stands for the same register in each
/// step. The value leaves the local, gets its element in three stack slots, and comes back.
/// Then the local still has the zeros of the second step, and their release does nothing.
const STEPS_OF_PUSH: [&str; 20] = [
    "$taken = load { i64, i64, i64 }, { i64, i64, i64 }* $local",
    "store { i64, i64, i64 } zeroinitializer, { i64, i64, i64 }* $local",
    "$word = extractvalue { i64, i64, i64 } $taken, 0",
    "$count = extractvalue { i64, i64, i64 } $taken, 1",
    "$room = extractvalue { i64, i64, i64 } $taken, 2",
    "$items = inttoptr i64 $word to i8*",
    "store i8* $items, i8** $ptr",
    "store i64 $count, i64* $len",
    "store i64 $room, i64* $cap",
    "call void $push(i8** $ptr, i64* $len, i64* $cap, ",
    "$new_items = load i8*, i8** $ptr",
    "$new_count = load i64, i64* $len",
    "$new_room = load i64, i64* $cap",
    "$new_word = ptrtoint i8* $new_items to i64",
    "$one = insertvalue { i64, i64, i64 } undef, i64 $new_word, 0",
    "$two = insertvalue { i64, i64, i64 } $one, i64 $new_count, 1",
    "$whole = insertvalue { i64, i64, i64 } $two, i64 $new_room, 2",
    "$old = load { i64, i64, i64 }, { i64, i64, i64 }* $local",
    "store { i64, i64, i64 } $whole, { i64, i64, i64 }* $local",
    "call void $release({ i64, i64, i64 } $old)",
];
/// The glue that ends a value of the last step.
const RELEASE: &str = "@aic_mem_release_";
/// The place of the call in `STEPS_OF_PUSH`.
const CALL_OF_PUSH: usize = 9;

/// What a register has to do with the value of the local.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Holds {
    /// The address of the local, or of a part of it.
    Local,
    /// The address of a stack slot that can have the address of the local.
    Pointer,
    /// The address of another stack slot that can have the value.
    Slot,
    /// The value, a part of it, or something that contains it or leads to it.
    Value,
    /// An address inside of the buffer.
    Items,
}

/// What an instruction does with the value or with an address of it.
enum Use<'a> {
    /// Nothing that lasts.
    Nothing,
    /// The register of the result has to do with the value too.
    Result(Holds),
    /// The value or its address is in this stack slot from here on.
    StoreTo(&'a str, Holds),
    /// The local gets another value, or the value another owner.
    EndsMark,
    /// The function that is called can add an owner.
    Call,
}

/// Gives a mark to each local list of the function that a loop writes or makes longer, when all
/// uses of its value are known. `lines` is the body, and starts with the label of the entry.
/// `is_plain` says whether the items of the list own nothing, for the name of a function for a
/// write. Then a write that has an address also has the only owner of the buffer.
/// `can_push` says whether generated code can push, for the name of a function for a push.
/// Returns the names of the functions that now need a version with a mark.
pub(super) fn add_marks(
    lines: &mut Vec<String>,
    is_plain: impl Fn(&str) -> bool,
    can_push: impl Fn(&str) -> bool,
) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let has_mark = |line: &String| line.contains(OWN_ELEMENT) || line.contains(PUSH_ELEMENT);
    if !lines.iter().any(has_mark) {
        return names;
    }
    let function = Function::new(lines);
    let mut writes: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut pushes: BTreeMap<&str, Vec<[usize; 20]>> = BTreeMap::new();
    for (at, line) in lines.iter().enumerate() {
        if let Some(local) = function.written_local(line) {
            writes.entry(local).or_default().push(at);
        } else if called(line).is_some_and(|name| can_push(&name[1..])) {
            if let Some((local, steps)) = function.steps_of_push(at) {
                pushes.entry(local).or_default().push(steps);
            }
        }
    }
    let mut cleared: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut marked: BTreeMap<usize, String> = BTreeMap::new();
    let mut set: BTreeMap<usize, String> = BTreeMap::new();
    let mut marks = Vec::new();
    for (local, writes) in writes {
        if !writes.iter().any(|at| function.runs_again(*at)) {
            continue;
        }
        let Some(ends) = function.ends_of_mark(local) else {
            continue;
        };
        let mark = format!("%owner.{}", local.trim_start_matches('%'));
        for at in ends {
            cleared.entry(at).or_default().push(mark.clone());
        }
        for at in writes {
            let is_plain = called(&lines[at]).is_some_and(|name| is_plain(&name[1..]));
            if is_plain && function.runs_again(at) {
                let label = function.checked_label(at);
                set.extend(label.map(|label| (label, mark.clone())));
            }
            marked.insert(at, mark.clone());
        }
        marks.push(mark);
    }
    for (local, pushes) in pushes {
        let mut calls = pushes.iter().map(|steps| steps[CALL_OF_PUSH]);
        if !calls.any(|at| function.runs_again(at)) {
            continue;
        }
        let Some(mut ends) = function.ends_of_mark(local) else {
            continue;
        };
        let mark = format!("%room.{}", local.trim_start_matches('%'));
        for steps in pushes {
            for step in steps {
                ends.remove(&step);
            }
            marked.insert(steps[CALL_OF_PUSH], mark.clone());
        }
        for at in ends {
            cleared.entry(at).or_default().push(mark.clone());
        }
        marks.push(mark);
    }
    if marks.is_empty() {
        return names;
    }
    let clear = |mark: &String| format!("  store i1 false, i1* {mark}");
    let mut out = Vec::with_capacity(lines.len() + 2 * marks.len() + cleared.len());
    for (at, line) in lines.iter().enumerate() {
        // Nothing reads a mark during a store or a call, so it can go away before it.
        out.extend(cleared.get(&at).into_iter().flatten().map(clear));
        out.push(match marked.get(&at) {
            Some(mark) => {
                let (name, line) = with_mark(line, mark);
                names.insert(name);
                line
            }
            None => line.clone(),
        });
        let known = set.get(&at);
        out.extend(known.map(|mark| format!("  store i1 true, i1* {mark}")));
        if at == 0 {
            out.extend(marks.iter().map(|mark| format!("  {mark} = alloca i1")));
            out.extend(marks.iter().map(clear));
        }
    }
    *lines = out;
    names
}

/// The name of the function with a mark for a function `name` without one.
pub(super) fn marked_name(name: &str) -> String {
    let name = format!("@{name}").replacen(OWN_ELEMENT, MARKED_ELEMENT, 1);
    name.replacen(PUSH_ELEMENT, MARKED_PUSH, 1)[1..].to_string()
}

/// The name of the function that `line` calls, and the same call with `mark`.
fn with_mark(line: &str, mark: &str) -> (String, String) {
    let name = called(line).expect("a write is a call")[1..].to_string();
    let line = line.replacen(
        &format!("@{name}("),
        &format!("@{}(", marked_name(&name)),
        1,
    );
    let end = line.rfind(')').expect("a call ends with a bracket");
    let line = format!("{}, i1* {mark}{}", &line[..end], &line[end..]);
    (name, line)
}

/// The body of a function, with the lines that define and use each register.
struct Function<'a> {
    lines: &'a [String],
    uses: HashMap<&'a str, Vec<usize>>,
    definitions: HashMap<&'a str, usize>,
    /// The line of each label, and the number of jumps to it.
    labels: HashMap<&'a str, usize>,
    jumps: HashMap<&'a str, usize>,
    /// The ranges of lines that run again.
    loops: Vec<(usize, usize)>,
}

impl<'a> Function<'a> {
    fn new(lines: &'a [String]) -> Self {
        let mut uses: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut definitions = HashMap::new();
        let mut labels = HashMap::new();
        let mut jumps = HashMap::new();
        let mut loops = Vec::new();
        for (at, line) in lines.iter().enumerate() {
            let text = line.trim_start();
            if text.starts_with(';') {
                continue;
            }
            if let Some(label) = text.strip_suffix(':') {
                labels.insert(label, at);
                continue;
            }
            let result = result_of(text);
            if let Some(result) = result {
                definitions.insert(result, at);
            }
            for register in registers(text).skip(usize::from(result.is_some())) {
                let lines = uses.entry(register).or_default();
                if lines.last() != Some(&at) {
                    lines.push(at);
                }
            }
            for target in text.split("label %").skip(1).map(name_in) {
                *jumps.entry(target).or_default() += 1;
                // A jump to a label that was there before.
                loops.extend(labels.get(target).map(|start| (*start, at)));
            }
        }
        Self {
            lines,
            uses,
            definitions,
            labels,
            jumps,
            loops,
        }
    }

    /// The label where the function goes on when the write at `at` has an address. The three
    /// lines after the call ask whether the address is null, because the index was wrong. With
    /// anything else between them, something could end the mark before the label.
    fn checked_label(&self, at: usize) -> Option<usize> {
        let lines = self.lines.get(at..at + 4)?;
        let [write, address, check, jump] = [0, 1, 2, 3].map(|at| lines[at].trim_start());
        let cast = address.split_once("= ptrtoint ")?.1;
        let is_cast = cast.contains(&format!(" {} to ", result_of(write)?));
        let is_check = check.ends_with(&format!("= icmp ne i64 {}, 0", result_of(address)?));
        // `br i1 %is_right, label %right, label %wrong`
        let targets = jump.strip_prefix(&format!("br i1 {}, label %", result_of(check)?))?;
        let right = name_in(targets);
        let is_only_way = self.jumps.get(right) == Some(&1);
        let label = self.labels.get(right).copied();
        label.filter(|_| is_cast && is_check && is_only_way)
    }

    fn runs_again(&self, at: usize) -> bool {
        let mut loops = self.loops.iter();
        loops.any(|(start, end)| (*start..=*end).contains(&at))
    }

    /// The stack slot that `register` is the address of, or of a part of it.
    fn slot_of(&self, register: &'a str) -> Option<&'a str> {
        let mut register = register;
        loop {
            let text = self.lines[*self.definitions.get(register)?].trim_start();
            match operation(text) {
                "alloca" => return Some(register),
                "getelementptr" | "bitcast" => register = registers(text).nth(1)?,
                _ => return None,
            }
        }
    }

    /// The local list that the call in `line` writes to.
    fn written_local(&self, line: &'a str) -> Option<&'a str> {
        if !called(line)?.starts_with(OWN_ELEMENT) {
            return None;
        }
        let words = registers(line).skip(1).take(3);
        let slots: BTreeSet<_> = words.map(|word| self.slot_of(word)).collect();
        let local = slots.first().copied().flatten()?;
        let slot = self.lines[*self.definitions.get(local)?].trim_start();
        let is_list = slot.ends_with(&format!(" = alloca {LIST_TYPE}"));
        (slots.len() == 1 && is_list).then_some(local)
    }

    /// The local list that the call of a push at `at` makes longer, and the lines of
    /// `STEPS_OF_PUSH`. `None` when the lines around the call do anything else.
    fn steps_of_push(&self, at: usize) -> Option<(&'a str, [usize; 20])> {
        let is_code = |at: &usize| !self.lines[*at].trim_start().starts_with(';');
        let mut steps = [at; 20];
        let mut before = (0..at).rev().filter(is_code);
        for step in steps[..CALL_OF_PUSH].iter_mut().rev() {
            *step = before.next()?;
        }
        let mut after = (at + 1..self.lines.len()).filter(is_code);
        for step in &mut steps[CALL_OF_PUSH + 1..] {
            *step = after.next()?;
        }
        let mut names = HashMap::new();
        for (step, pattern) in STEPS_OF_PUSH.iter().enumerate() {
            let rest = fits(pattern, self.lines[steps[step]].trim_start(), &mut names)?;
            // The element is behind the slots.
            if !rest.is_empty() && step != CALL_OF_PUSH {
                return None;
            }
        }
        // What is in another place than the stack would count as an owner.
        let is_slot = |name| self.slot_of(names[name]) == Some(names[name]);
        let are_slots = ["local", "ptr", "len", "cap"].into_iter().all(is_slot);
        let local = names["local"];
        let slot = self.lines[*self.definitions.get(local)?].trim_start();
        let is_list = slot.ends_with(&format!(" = alloca {LIST_TYPE}"));
        let is_release = names["release"].starts_with(RELEASE);
        (is_release && are_slots && is_list).then_some((local, steps))
    }

    /// The lines before which the mark of `local` goes away. `None` when the function
    /// uses its value in a way that this pass does not know.
    fn ends_of_mark(&self, local: &'a str) -> Option<BTreeSet<usize>> {
        let mut ends = BTreeSet::new();
        let mut holds = BTreeMap::from([(local, Holds::Local)]);
        let mut open = vec![local];
        while let Some(register) = open.pop() {
            let held = holds[register];
            for at in self.uses.get(register).into_iter().flatten() {
                let text = self.lines[*at].trim_start();
                let mut found = Vec::new();
                match self.follow(text, register, held)? {
                    Use::Nothing => {}
                    Use::Result(held) => found.push((result_of(text)?, held)),
                    Use::StoreTo(slot, held) => found.push((slot, held)),
                    Use::EndsMark => {
                        ends.insert(*at);
                    }
                    Use::Call => {
                        ends.insert(*at);
                        // The function can put the value into each slot that it gets.
                        let slots = registers(text).filter_map(|operand| self.slot_of(operand));
                        found.extend(slots.map(|slot| (slot, Holds::Slot)));
                        let result = result_of(text).filter(|_| !gives_number(text));
                        found.extend(result.map(|result| (result, Holds::Value)));
                    }
                }
                for (register, held) in found {
                    match holds.insert(register, held) {
                        None => open.push(register),
                        Some(known) if known == held => {}
                        // Each store to the local ends the mark, also one of its value.
                        Some(Holds::Local) if held == Holds::Slot => {
                            holds.insert(register, Holds::Local);
                        }
                        Some(_) => return None,
                    }
                }
            }
        }
        Some(ends)
    }

    /// What the instruction `text` does with `register`. `None` when it is not known.
    fn follow(&self, text: &'a str, register: &str, held: Holds) -> Option<Use<'a>> {
        Some(match operation(text) {
            "load" => match held {
                // What is in the buffer is another value.
                Holds::Items => Use::Nothing,
                Holds::Pointer => Use::Result(Holds::Local),
                Holds::Local | Holds::Slot | Holds::Value => Use::Result(Holds::Value),
            },
            "store" => {
                let place = registers(text).last()?;
                if place == register {
                    return Some(match held {
                        Holds::Local => Use::EndsMark,
                        _ => Use::Nothing,
                    });
                }
                match (held, self.slot_of(place)) {
                    (Holds::Local, Some(slot)) if slot == place => {
                        Use::StoreTo(slot, Holds::Pointer)
                    }
                    (Holds::Slot | Holds::Value | Holds::Items, Some(slot)) => {
                        Use::StoreTo(slot, Holds::Slot)
                    }
                    (Holds::Value | Holds::Items, None) => Use::EndsMark,
                    _ => return None,
                }
            }
            _ if held == Holds::Pointer => return None,
            "getelementptr" if registers(text).nth(1) != Some(register) => Use::Nothing,
            "getelementptr" | "bitcast" => Use::Result(held),
            "call" => {
                // A function value has no name here.
                let callee = called(text).unwrap_or_default();
                let only_reads = match held {
                    Holds::Local => callee.starts_with(OWN_ELEMENT),
                    Holds::Value | Holds::Items => callee.starts_with(READ_ELEMENT),
                    Holds::Slot | Holds::Pointer => false,
                };
                if only_reads || callee.starts_with(DEBUG_CALL) {
                    Use::Nothing
                } else {
                    Use::Call
                }
            }
            _ if held == Holds::Local => return None,
            "inttoptr" => Use::Result(Holds::Items),
            // Only the first word of a list leads to its buffer.
            "extractvalue" if is_number_of_list(text) => Use::Nothing,
            "ptrtoint" | "extractvalue" | "insertvalue" | "select" | "phi" | "freeze" => {
                Use::Result(Holds::Value)
            }
            "br" | "switch" | "ret" => Use::Nothing,
            // A number from the same struct.
            "icmp" | "fcmp" | "add" | "sub" | "mul" | "sdiv" | "udiv" | "srem" | "urem" | "and"
            | "or" | "xor" | "shl" | "lshr" | "ashr" | "fadd" | "fsub" | "fmul" | "fdiv"
            | "frem" | "fneg" | "trunc" | "zext" | "sext" | "sitofp" | "uitofp" | "fptosi"
            | "fptoui" | "fpext" | "fptrunc" => Use::Nothing,
            _ => return None,
        })
    }
}

/// Whether `text` starts like `pattern`, in which `$name` stands for a register or a function.
/// The same name has to be the same word each time. Returns the rest of the text.
fn fits<'a>(
    pattern: &'static str,
    text: &'a str,
    names: &mut HashMap<&'static str, &'a str>,
) -> Option<&'a str> {
    let mut parts = pattern.split('$');
    let mut rest = text.strip_prefix(parts.next()?)?;
    for part in parts {
        let name = name_in(part);
        let sign = usize::from(rest.starts_with(['%', '@']));
        let (word, behind) = rest.split_at(sign + name_in(&rest[sign..]).len());
        if *names.entry(name).or_insert(word) != word {
            return None;
        }
        rest = behind.strip_prefix(&part[name.len()..])?;
    }
    Some(rest)
}

/// `extractvalue` of the length or of the capacity of a list.
fn is_number_of_list(text: &str) -> bool {
    text.split_once(" = extractvalue ")
        .and_then(|(_, rest)| rest.strip_prefix(LIST_TYPE))
        .and_then(|rest| rest.split_once(", "))
        .is_some_and(|(_, index)| matches!(name_in(index), "1" | "2"))
}

/// Whether the call returns a number, which leads to no buffer.
fn gives_number(text: &str) -> bool {
    text.split_once("call ").is_some_and(|(_, rest)| {
        let ty = rest.split_whitespace().next().unwrap_or_default();
        let bits = ty.strip_prefix('i').unwrap_or_default();
        matches!(ty, "double" | "float") || bits.parse::<u32>().is_ok()
    })
}

/// The name of the function that `line` calls, with its `@`.
fn called(line: &str) -> Option<&str> {
    let text = line.trim_start();
    if operation(text) != "call" {
        return None;
    }
    let start = text.find('@')?;
    let end = start + text[start..].find('(')?;
    Some(&text[start..end])
}

/// The register that gets the result of the instruction.
fn result_of(text: &str) -> Option<&str> {
    let (result, _) = text.split_once(" = ")?;
    (result.starts_with('%') && !result.contains(' ')).then_some(result)
}

/// The name of the instruction, without the words in front of `call`.
fn operation(text: &str) -> &str {
    let text = match result_of(text) {
        Some(result) => &text[result.len() + " = ".len()..],
        None => text,
    };
    let mut words = text.split_whitespace();
    match words.next().unwrap_or_default() {
        "tail" | "musttail" | "notail" => words.next().unwrap_or_default(),
        word => word,
    }
}

/// The part of `text` up to the first sign that no name has.
fn name_in(text: &str) -> &str {
    let is_end = |sign: char| !(sign.is_ascii_alphanumeric() || "._$-".contains(sign));
    &text[..text.find(is_end).unwrap_or(text.len())]
}

/// The registers in `text` from left to right, each with its `%`. Labels are not in it.
fn registers(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices('%')
        .filter(|(at, _)| !text[..*at].ends_with("label "))
        .map(|(at, _)| &text[at..at + 1 + name_in(&text[at + 1..]).len()])
}

#[cfg(test)]
mod tests {
    use super::*;

    const WRITE: &str = "  %words = getelementptr inbounds { i64, i64, i64 }, { i64, i64, i64 }* %list, i32 0, i32 0
  %len = getelementptr inbounds { i64, i64, i64 }, { i64, i64, i64 }* %list, i32 0, i32 1
  %cap = getelementptr inbounds { i64, i64, i64 }, { i64, i64, i64 }* %list, i32 0, i32 2
  %data = bitcast i64* %words to i8**
  %item = call i64* @aic_mem_vec_own_2(i8** %data, i64* %len, i64* %cap, i64 7)
  %address = ptrtoint i64* %item to i64
  %is_right = icmp ne i64 %address, 0
  br i1 %is_right, label %right, label %wrong
wrong:
  unreachable
right:
  store i64 1, i64* %item";

    /// A loop that writes to the local `%list`, with `rest` behind the write.
    fn in_loop(rest: &str) -> Vec<String> {
        let text = format!(
            "entry:
  %list = alloca {{ i64, i64, i64 }}
  %other = alloca {{ i64, i64, i64 }}
  %pointer = alloca {{ i64, i64, i64 }}*
  store {{ i64, i64, i64 }} %start, {{ i64, i64, i64 }}* %list
  br label %body
body:
{WRITE}
  %value = load {{ i64, i64, i64 }}, {{ i64, i64, i64 }}* %list
{rest}
  br i1 %again, label %body, label %done
done:
  ret void"
        );
        text.lines().map(str::to_string).collect()
    }

    /// The lines behind each place where the mark goes away, without the one in the
    /// entry. `None` when the local has no mark.
    fn ends(mut lines: Vec<String>) -> Option<Vec<String>> {
        let before = lines.clone();
        let mut with_owners = before.clone();
        let names = add_marks(&mut lines, |name| name == "aic_mem_vec_own_2", |_| true);
        assert_eq!(add_marks(&mut with_owners, |_| false, |_| true), names);
        if names.is_empty() {
            assert_eq!(lines, before, "a function without a mark stays as it is");
            return None;
        }
        assert_eq!(names, BTreeSet::from(["aic_mem_vec_own_2".to_string()]));
        assert_eq!(lines[1], "  %owner.list = alloca i1");
        assert_eq!(lines[2], "  store i1 false, i1* %owner.list");
        let writes = lines.iter().filter(|line| line.contains("_vec_marked_2("));
        for write in writes {
            assert!(write.ends_with("i64 7, i1* %owner.list)"), "{write}");
        }
        // Behind the check of the index, the mark is set again. Items that own something can
        // have a buffer that gets no mark.
        let set = "  store i1 true, i1* %owner.list";
        let at = lines.iter().position(|line| line == "right:");
        assert_eq!(at.map(|at| lines[at + 1].as_str()), Some(set));
        lines.retain(|line| line != set);
        assert_eq!(lines, with_owners);
        let is_end = |pair: &&[String]| pair[0] == lines[2];
        let ends = lines[2..].windows(2).filter(is_end).skip(1);
        Some(ends.map(|pair| pair[1].trim().to_string()).collect())
    }

    /// The same without the store in front of the loop, which each test has.
    fn ends_in_loop(rest: &str) -> Option<Vec<String>> {
        let mut ends = ends(in_loop(rest))?;
        assert!(ends.remove(0).ends_with("%start, { i64, i64, i64 }* %list"));
        Some(ends)
    }

    #[test]
    fn a_read_keeps_the_mark() {
        let read = "  %word = extractvalue { i64, i64, i64 } %value, 0
  %count = extractvalue { i64, i64, i64 } %value, 1
  %items = inttoptr i64 %word to i8*
  %found = call i64 @aic_mem_vec_read_1(i8* %items, i64 %count, i64 %count, i64 3, i64* %out)
  %typed = bitcast i8* %items to i64*
  %place = getelementptr inbounds i64, i64* %typed, i64 %count
  %number = load i64, i64* %place
  call void @print(i64 %number, i64 %count)
  ; own slot %list @aic_mem_release_0 { i64, i64, i64 }";
        assert_eq!(ends_in_loop(read), Some(vec![]));
    }

    #[test]
    fn a_store_and_a_call_with_the_value_end_the_mark() {
        for end in [
            "store { i64, i64, i64 } %next, { i64, i64, i64 }* %list",
            "store { i64, i64, i64 } zeroinitializer, { i64, i64, i64 }* %list",
            "call void @aic_mem_retain_0({ i64, i64, i64 } %value)",
            "%length = call i64 @count({ i64, i64, i64 }* %list)",
            "%made = call { i8*, i8* } %function(i8* %env, { i64, i64, i64 } %value)",
        ] {
            assert_eq!(
                ends_in_loop(&format!("  {end}")),
                Some(vec![end.to_string()])
            );
        }
    }

    #[test]
    fn the_mark_follows_the_value_through_slots_and_structs() {
        let kept = "  store { i64, i64, i64 } %value, { i64, i64, i64 }* %other
  %copy = load { i64, i64, i64 }, { i64, i64, i64 }* %other
  %pair = insertvalue { i64, { i64, i64, i64 } } undef, { i64, i64, i64 } %copy, 1
  %part = extractvalue { i64, { i64, i64, i64 } } %pair, 1
  %word = extractvalue { i64, i64, i64 } %part, 0
  %buffer = inttoptr i64 %word to i8*
  call void @aic_mem_retain(i8* %buffer)";
        let retain = "call void @aic_mem_retain(i8* %buffer)";
        assert_eq!(ends_in_loop(kept), Some(vec![retain.to_string()]));
    }

    #[test]
    fn what_a_call_gives_back_can_have_the_value() {
        let shared = "  call void @fill({ i64, i64, i64 }* %other, { i64, i64, i64 } %value)
  %filled = load { i64, i64, i64 }, { i64, i64, i64 }* %other
  call void @keep({ i64, i64, i64 } %filled)
  %same = call { i64, i64, i64 } @same({ i64, i64, i64 } %value)
  call void @keep({ i64, i64, i64 } %same)";
        assert_eq!(ends_in_loop(shared).map(|ends| ends.len()), Some(4));
    }

    #[test]
    fn a_store_outside_of_the_stack_ends_the_mark() {
        let heap = "  %block = call i8* @aic_rt_alloc(i64 24)
  %place = bitcast i8* %block to { i64, i64, i64 }*
  store { i64, i64, i64 } %value, { i64, i64, i64 }* %place
  call void @keep(i8* %block)";
        let store = "store { i64, i64, i64 } %value, { i64, i64, i64 }* %place";
        assert_eq!(ends_in_loop(heap), Some(vec![store.to_string()]));
    }

    #[test]
    fn a_closure_that_borrows_the_list_ends_the_mark_at_its_call() {
        let lent = "  store { i64, i64, i64 } %value, { i64, i64, i64 }* %other
  %raw = bitcast { i64, i64, i64 }* %other to i8*
  %closure = insertvalue { i8*, i8* } undef, i8* %raw, 1
  %env = extractvalue { i8*, i8* } %closure, 1
  %result = call i64 %function(i8* %env)";
        let call = "%result = call i64 %function(i8* %env)";
        assert_eq!(ends_in_loop(lent), Some(vec![call.to_string()]));
    }

    #[test]
    fn a_store_through_a_reference_ends_the_mark() {
        let reference = "  store { i64, i64, i64 }* %list, { i64, i64, i64 }** %pointer
  %place = load { i64, i64, i64 }*, { i64, i64, i64 }** %pointer
  %taken = load { i64, i64, i64 }, { i64, i64, i64 }* %place
  store { i64, i64, i64 } zeroinitializer, { i64, i64, i64 }* %place";
        let store = "store { i64, i64, i64 } zeroinitializer, { i64, i64, i64 }* %place";
        assert_eq!(ends_in_loop(reference), Some(vec![store.to_string()]));
    }

    #[test]
    fn a_value_that_the_pass_cannot_follow_gets_no_mark() {
        for hidden in [
            // The address of the local outside of the stack.
            "  store { i64, i64, i64 }* %list, { i64, i64, i64 }** %unknown",
            "  %address = ptrtoint { i64, i64, i64 }* %list to i64",
            "  %pair = insertvalue { i8*, { i64, i64, i64 }* } undef, { i64, i64, i64 }* %list, 1",
            "  %strange = unknown { i64, i64, i64 } %value",
        ] {
            assert_eq!(ends_in_loop(hidden), None, "{hidden}");
        }
    }

    #[test]
    fn only_a_write_in_a_loop_gets_a_mark() {
        let mut lines = in_loop("");
        lines.retain(|line| !line.contains("label %body, label %done"));
        assert_eq!(ends(lines), None);
    }

    #[test]
    fn only_a_whole_local_gets_a_mark() {
        let lines = in_loop("");
        let part = "  %list = getelementptr inbounds { { i64, i64, i64 } }, { { i64, i64, i64 } }* %whole, i32 0, i32 0";
        let lines = lines
            .into_iter()
            .map(|line| match line.contains("%list = alloca") {
                true => format!("  %whole = alloca {{ {{ i64, i64, i64 }} }}\n{part}"),
                false => line,
            });
        let lines = lines.flat_map(|line| line.lines().map(str::to_string).collect::<Vec<_>>());
        assert_eq!(ends(lines.collect()), None);
    }

    #[test]
    fn the_mark_is_set_only_where_the_index_is_right() {
        let marks_set = |from: &str, to: &str| {
            let text = in_loop("").join("\n");
            assert!(text.contains(from), "{from}");
            let changed = text.replacen(from, to, 1);
            let mut lines: Vec<String> = changed.lines().map(str::to_string).collect();
            assert_eq!(add_marks(&mut lines, |_| true, |_| true).len(), 1, "{to}");
            let set = "  store i1 true, i1* %owner.list";
            lines.iter().filter(|line| *line == set).count()
        };
        let check = "  br i1 %is_right, label %right, label %wrong";
        assert_eq!(marks_set(check, check), 1);
        for (from, to) in [
            // A call between the write and the question can end the mark.
            (
                "  %is_right = icmp",
                "  call void @aic_mem_retain(i8* null)\n  %is_right = icmp",
            ),
            // Another question, and no question.
            ("icmp ne i64 %address, 0", "icmp ne i64 %address, 8"),
            ("icmp ne i64 %address, 0", "icmp eq i64 %address, 0"),
            (check, "  br label %right"),
            // A second way to the label, without a write.
            ("wrong:\n  unreachable", "wrong:\n  br label %right"),
        ] {
            assert_eq!(marks_set(from, to), 0, "{to}");
        }
    }

    /// `list = list.push(%number)` for the local `%list`, as the generator writes it.
    const PUSH: &str = "  %taken = load { i64, i64, i64 }, { i64, i64, i64 }* %list
  store { i64, i64, i64 } zeroinitializer, { i64, i64, i64 }* %list
  %t1 = extractvalue { i64, i64, i64 } %taken, 0
  %t2 = extractvalue { i64, i64, i64 } %taken, 1
  %t3 = extractvalue { i64, i64, i64 } %taken, 2
  %t4 = inttoptr i64 %t1 to i8*
  store i8* %t4, i8** %ptr
  store i64 %t2, i64* %len
  store i64 %t3, i64* %cap
  call void @aic_mem_vec_push_1(i8** %ptr, i64* %len, i64* %cap, i64 %number)
  %t5 = load i8*, i8** %ptr
  %t6 = load i64, i64* %len
  %t7 = load i64, i64* %cap
  %t8 = ptrtoint i8* %t5 to i64
  %t9 = insertvalue { i64, i64, i64 } undef, i64 %t8, 0
  %t10 = insertvalue { i64, i64, i64 } %t9, i64 %t6, 1
  %t11 = insertvalue { i64, i64, i64 } %t10, i64 %t7, 2
  %old = load { i64, i64, i64 }, { i64, i64, i64 }* %list
  store { i64, i64, i64 } %t11, { i64, i64, i64 }* %list
  call void @aic_mem_release_0({ i64, i64, i64 } %old)";

    /// A loop that pushes to the local `%list`, with `rest` behind the push.
    fn push_in_loop(push: &str, rest: &str) -> Vec<String> {
        let text = format!(
            "entry:
  %list = alloca {{ i64, i64, i64 }}
  %other = alloca {{ i64, i64, i64 }}
  %ptr = alloca i8*
  %len = alloca i64
  %cap = alloca i64
  store {{ i64, i64, i64 }} %start, {{ i64, i64, i64 }}* %list
  br label %body
body:
{push}
{rest}
  br i1 %again, label %body, label %done
done:
  ret void"
        );
        text.lines().map(str::to_string).collect()
    }

    /// The lines behind each place where the mark for `push` goes away, without the one in the
    /// entry and the store in front of the loop. `None` when `push` has no mark.
    fn ends_of_push(mut lines: Vec<String>) -> Option<Vec<String>> {
        let before = lines.clone();
        let names = add_marks(&mut lines, |_| true, |name| name == "aic_mem_vec_push_1");
        if names.is_empty() {
            assert_eq!(lines, before, "a function without a mark stays as it is");
            return None;
        }
        assert_eq!(names, BTreeSet::from(["aic_mem_vec_push_1".to_string()]));
        assert_eq!(lines[1], "  %room.list = alloca i1");
        assert_eq!(lines[2], "  store i1 false, i1* %room.list");
        let is_push = |line: &&String| line.contains("@aic_mem_vec_marked_push_1(");
        let push = lines.iter().find(is_push).expect("a call with the mark");
        assert!(push.ends_with("i64 %number, i1* %room.list)"), "{push}");
        let is_end = |pair: &&[String]| pair[0] == lines[2];
        let ends = lines[2..].windows(2).filter(is_end).skip(1);
        let mut ends: Vec<_> = ends.map(|pair| pair[1].trim().to_string()).collect();
        assert!(ends.remove(0).ends_with("%start, { i64, i64, i64 }* %list"));
        Some(ends)
    }

    #[test]
    fn a_push_to_the_same_local_keeps_its_mark() {
        assert_eq!(ends_of_push(push_in_loop(PUSH, "")), Some(vec![]));
        // The notes for a `drop` method that panics.
        let call = "  call void @aic_mem_vec_push_1(";
        let noted = PUSH.replace(call, &format!("  ; own slot %ptr\n{call}"));
        assert_eq!(ends_of_push(push_in_loop(&noted, "")), Some(vec![]));
        let read = "  %value = load { i64, i64, i64 }, { i64, i64, i64 }* %list
  %word = extractvalue { i64, i64, i64 } %value, 0
  %count = extractvalue { i64, i64, i64 } %value, 1
  %items = inttoptr i64 %word to i8*
  %found = call i64 @aic_mem_vec_read_1(i8* %items, i64 %count, i64 %count, i64 3, i64* %out)";
        assert_eq!(ends_of_push(push_in_loop(PUSH, read)), Some(vec![]));
    }

    #[test]
    fn each_other_use_of_the_list_ends_the_mark_of_a_push() {
        let retain = "  %value = load { i64, i64, i64 }, { i64, i64, i64 }* %list
  call void @aic_mem_retain_0({ i64, i64, i64 } %value)";
        let store = "  store { i64, i64, i64 } %next, { i64, i64, i64 }* %list";
        // The slots of the call still have the list after it.
        let slot = "  %late = load i8*, i8** %ptr\n  call void @keep(i8* %late)";
        let lent = "  call void @fill({ i64, i64, i64 }* %list)";
        for rest in [retain, store, slot, lent] {
            let end = rest.lines().last().expect("a line").trim().to_string();
            assert_eq!(ends_of_push(push_in_loop(PUSH, rest)), Some(vec![end]));
        }
        let hidden = "  %address = ptrtoint { i64, i64, i64 }* %list to i64";
        assert_eq!(ends_of_push(push_in_loop(PUSH, hidden)), None);
    }

    #[test]
    fn a_push_in_any_other_form_gets_no_mark() {
        for (from, to) in [
            // The list goes to another local, or comes from one.
            (
                "%t11, { i64, i64, i64 }* %list",
                "%t11, { i64, i64, i64 }* %other",
            ),
            (
                "%taken = load { i64, i64, i64 }, { i64, i64, i64 }* %list",
                "%taken = load { i64, i64, i64 }, { i64, i64, i64 }* %other",
            ),
            // The local keeps its value, so there are two of it.
            (
                "  store { i64, i64, i64 } zeroinitializer, { i64, i64, i64 }* %list\n",
                "",
            ),
            // Something runs between the steps, or a part comes from another value.
            ("  %t5 = load", "  call void @other()\n  %t5 = load"),
            ("i64 %t6, 1", "i64 %number, 1"),
            // An element type whose lists only the runtime can change.
            ("@aic_mem_vec_push_1(", "@aic_mem_vec_push_3("),
        ] {
            assert!(PUSH.contains(from), "{from}");
            let push = PUSH.replacen(from, to, 1);
            assert_eq!(ends_of_push(push_in_loop(&push, "")), None, "{to}");
        }
        let mut lines = push_in_loop(PUSH, "");
        lines.retain(|line| !line.contains("label %body, label %done"));
        assert_eq!(ends_of_push(lines), None, "a push outside of a loop");
    }

    #[test]
    fn a_push_and_a_write_have_marks_of_their_own() {
        let mut write: Vec<_> = in_loop("").split_off(7);
        write.truncate(write.len() - 4);
        let mut lines = push_in_loop(
            PUSH,
            &write
                .join("\n")
                .replace("%len", "%count")
                .replace("%cap", "%room"),
        );
        let names = add_marks(&mut lines, |_| true, |_| true);
        let both = ["aic_mem_vec_own_2", "aic_mem_vec_push_1"].map(str::to_string);
        assert_eq!(names, BTreeSet::from(both));
        let ends = |mark: &str| {
            let end = format!("  store i1 false, i1* {mark}");
            lines.iter().filter(|line| **line == end).count()
        };
        // In the entry and in front of the loop. The mark of a write also ends at each step of a push.
        assert_eq!(ends("%room.list"), 2);
        assert!(ends("%owner.list") > 2);
    }
}
