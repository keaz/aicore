//! Arguments that are aggregates with small fields.
//!
//! When a function only stores an argument to a slot of the same size as the place of
//! the argument on the stack, LLVM uses that place as the slot and makes no copy. It
//! compares the slot with the place of the first field. On Apple arm64 at `-O0` each
//! field has a place of 4 bytes, also a `Bool`, so for `{ i1, i1, i1, i1 }` the sizes
//! are equal and the fields after the first one are read at wrong addresses.
//!
//! LLVM does this only for a store of the whole argument. Here each field gets a store
//! of its own.

/// No field has a larger place on the stack, on any target. A larger aggregate is
/// never mistaken for one field, so its store stays as it is: an enum with many
/// variants has a field for each of them.
const LARGEST_PLACE: usize = 16;

/// Splits the stores of whole arguments in the functions of a module.
pub(super) fn store_arguments_by_field(lines: &mut Vec<String>) {
    let mut params = Vec::new();
    let mut count = 0;
    let mut out = Vec::with_capacity(lines.len());
    for line in std::mem::take(lines) {
        if line.starts_with("define ") {
            params = small_field_params(&line);
            count = 0;
        } else if let Some((param, slot)) = params.iter().find_map(|param| {
            let slot = param.slot_of_store(&line)?;
            Some((param, slot))
        }) {
            param.store_fields(&param.ty, &mut Vec::new(), slot, &mut count, &mut out);
            continue;
        }
        out.push(line);
    }
    *lines = out;
}

struct Param {
    ty: String,
    /// With the `%`.
    name: String,
}

impl Param {
    /// The slot of `  store <ty> <name>, <ty>* <slot>`.
    fn slot_of_store<'l>(&self, line: &'l str) -> Option<&'l str> {
        let rest = line.strip_prefix("  store ")?.strip_prefix(&self.ty)?;
        let rest = rest.strip_prefix(' ')?.strip_prefix(&self.name)?;
        let rest = rest.strip_prefix(", ")?.strip_prefix(&self.ty)?;
        rest.strip_prefix("* ")
    }

    /// Stores the part of the argument at `path`, which has the type `ty`.
    fn store_fields(
        &self,
        ty: &str,
        path: &mut Vec<usize>,
        slot: &str,
        count: &mut usize,
        out: &mut Vec<String>,
    ) {
        if has_small_field(ty) {
            for (index, field) in fields(ty).into_iter().flatten().enumerate() {
                path.push(index);
                self.store_fields(&field, path, slot, count, out);
                path.pop();
            }
            return;
        }
        let Self {
            ty: whole, name, ..
        } = self;
        let of = |prefix: &str| {
            let indices = path.iter().map(|index| format!(", {prefix}{index}"));
            indices.collect::<String>()
        };
        out.extend([
            format!(
                "  {name}.field{count} = extractvalue {whole} {name}{}",
                of("")
            ),
            format!(
                "  {name}.slot{count} = getelementptr inbounds {whole}, {whole}* {slot}, i32 0{}",
                of("i32 ")
            ),
            format!("  store {ty} {name}.field{count}, {ty}* {name}.slot{count}"),
        ]);
        *count += 1;
    }
}

/// The parameters of `define <ty> @<name>(<params>) .. {` that need a store by field.
fn small_field_params(head: &str) -> Vec<Param> {
    let params = head.split_once(" @").and_then(|(_, rest)| {
        let (_, rest) = rest.split_once('(')?;
        Some(rest.rsplit_once(')')?.0)
    });
    split_at_commas(params.unwrap_or_default())
        .into_iter()
        .filter_map(|param| param.rsplit_once(' '))
        .filter(|(ty, _)| has_small_field(ty) && size(ty) <= LARGEST_PLACE)
        .map(|(ty, name)| Param {
            ty: ty.to_string(),
            name: name.to_string(),
        })
        .collect()
}

/// The types of the fields of `{ .. }`, or of a type with a name.
fn fields(ty: &str) -> Option<Vec<String>> {
    let in_full = super::type_names::text_of(ty);
    let ty = in_full.as_deref().unwrap_or(ty);
    let inner = ty.strip_prefix("{ ")?.strip_suffix(" }")?;
    let fields = split_at_commas(inner).into_iter();
    Some(fields.map(str::to_string).collect())
}

/// Whether `ty` is an aggregate with a field of less than 4 bytes in it.
fn has_small_field(ty: &str) -> bool {
    let is_small = |field: &str| match fields(field) {
        Some(_) => has_small_field(field),
        None => size(field) < 4,
    };
    fields(ty).is_some_and(|fields| fields.iter().any(|field| is_small(field)))
}

/// The bytes of `ty` without padding. A pointer counts as on the smallest target.
fn size(ty: &str) -> usize {
    match ty {
        "i1" | "i8" => 1,
        "i16" => 2,
        "i64" | "double" => 8,
        "i128" => 16,
        _ => fields(ty).map_or(4, |fields| fields.iter().map(|field| size(field)).sum()),
    }
}

/// Splits a list of types or parameters at its own commas, not at those inside of a
/// type.
fn split_at_commas(list: &str) -> Vec<&str> {
    let (mut parts, mut depth, mut start) = (Vec::new(), 0, 0);
    for (at, byte) in list.bytes().enumerate() {
        match byte {
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => depth -= 1,
            b',' if depth == 0 => {
                parts.push(list[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    let last = list[start..].trim();
    if !last.is_empty() {
        parts.push(last);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewrite(text: &str) -> String {
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        store_arguments_by_field(&mut lines);
        lines.join("\n")
    }

    #[test]
    fn an_argument_with_small_fields_is_stored_field_by_field() {
        let text = "\
define void @f(i8* %p, { { i8, i16 }, { float, i32 } } %arg1, void (i8*, i8*)* %g) !dbg !7 {
entry:
  %t0 = alloca { { i8, i16 }, { float, i32 } }
  store { { i8, i16 }, { float, i32 } } %arg1, { { i8, i16 }, { float, i32 } }* %t0
  ret void
}";
        let expected = "\
define void @f(i8* %p, { { i8, i16 }, { float, i32 } } %arg1, void (i8*, i8*)* %g) !dbg !7 {
entry:
  %t0 = alloca { { i8, i16 }, { float, i32 } }
  %arg1.field0 = extractvalue { { i8, i16 }, { float, i32 } } %arg1, 0, 0
  %arg1.slot0 = getelementptr inbounds { { i8, i16 }, { float, i32 } }, { { i8, i16 }, { float, i32 } }* %t0, i32 0, i32 0, i32 0
  store i8 %arg1.field0, i8* %arg1.slot0
  %arg1.field1 = extractvalue { { i8, i16 }, { float, i32 } } %arg1, 0, 1
  %arg1.slot1 = getelementptr inbounds { { i8, i16 }, { float, i32 } }, { { i8, i16 }, { float, i32 } }* %t0, i32 0, i32 0, i32 1
  store i16 %arg1.field1, i16* %arg1.slot1
  %arg1.field2 = extractvalue { { i8, i16 }, { float, i32 } } %arg1, 1
  %arg1.slot2 = getelementptr inbounds { { i8, i16 }, { float, i32 } }, { { i8, i16 }, { float, i32 } }* %t0, i32 0, i32 1
  store { float, i32 } %arg1.field2, { float, i32 }* %arg1.slot2
  ret void
}";
        assert_eq!(rewrite(text), expected);
    }

    #[test]
    fn other_stores_stay() {
        let text = "\
define void @f(i1 %arg0, { i8*, i64, i64 } %arg1, { i32, i32 } %arg2, { i1, i1 } %arg3, { i1, i64, i64 } %arg4) {
  store i1 %arg0, i1* %t0
  store { i8*, i64, i64 } %arg1, { i8*, i64, i64 }* %t1
  store { i32, i32 } %arg2, { i32, i32 }* %t2
  store { i1, i1 } %t9, { i1, i1 }* %t3
  store { i1, i64, i64 } %arg4, { i1, i64, i64 }* %t4
  ret void
}
define void @g({ i1, i1 }* %arg3) {
  store { i1, i1 } zeroinitializer, { i1, i1 }* %arg3
  ret void
}";
        assert_eq!(rewrite(text), text);
    }
}
