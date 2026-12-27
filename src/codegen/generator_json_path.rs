//! The place of an error in a JSON text: the path in a `JsonError`, such as
//! `notes[2].title`.
//!
//! A function for JSON returns the number of an error, and nobody makes a path as long as
//! there is none. When a part of a value fails, `@aic_json_error_in` puts the name of the
//! part in front of the path: the innermost function first, and each one around it then.

use super::generator_json_read::SLICE_TYPE;
use super::generator_json_write::HAS_ERROR;
use super::generator_memory::GlueKind;
use super::generator_traits::TEXT_TYPE;
use super::*;

/// The numbers that the runtime has for the errors. `UnknownVariant` has a text, so it is
/// always a value ([`HAS_ERROR`]).
pub(super) const JSON_ERRORS: [(i64, &str); 7] = [
    (1, "InvalidJson"),
    (2, "InvalidType"),
    (3, "MissingField"),
    (4, "InvalidNumber"),
    (5, "InvalidString"),
    (6, "InvalidInput"),
    (7, "Internal"),
];

/// A part of a value in JSON.
#[derive(Clone, Copy)]
pub(super) enum JsonPart<'a> {
    Field(&'a str),
    /// The pointer and the length of the name of a field that the program finds out.
    FieldNamed(&'a str),
    /// The `String` with the key of an entry in a map.
    Key(&'a str),
    /// The number of the item in a list.
    Item(&'a str),
}

impl Generator<'_> {
    /// Adds the code of `push`, which reads or writes a part of the value.
    pub(super) fn push_json_part(
        &mut self,
        part: JsonPart<'_>,
        lines: &mut Vec<String>,
        push: impl FnOnce(&mut Self, &mut Vec<String>),
    ) {
        let start = lines.len();
        push(self, lines);
        self.push_json_part_since(part, start, lines);
    }

    /// The lines from `start` on read or write a part of the value: where they leave the
    /// function with an error, the error gets the name of the part first.
    pub(super) fn push_json_part_since(
        &mut self,
        part: JsonPart<'_>,
        start: usize,
        lines: &mut Vec<String>,
    ) {
        const EXIT: &str = "label %finish";
        if !lines[start..].iter().any(|line| line.ends_with(EXIT)) {
            return;
        }
        let [failed, next] = ["json_failed", "json"].map(|name| self.new_label(name));
        for line in &mut lines[start..] {
            if let Some(jump) = line.strip_suffix(EXIT) {
                *line = format!("{jump}label %{failed}");
            }
        }
        lines.extend([format!("  br label %{next}"), format!("{failed}:")]);
        self.push_json_error_in(part, lines);
        lines.push(format!("{next}:"));
    }

    /// Leaves the function with the error in `%code` and `%error`, which gets the name of
    /// the part.
    pub(super) fn push_json_error_in(&mut self, part: JsonPart<'_>, lines: &mut Vec<String>) {
        let Some(error_ty) = self.json_error_type(crate::span::Span::new(0, 0)) else {
            return;
        };
        let [ptr, len, index] = match part {
            JsonPart::Field(name) => [
                self.json_name_constant(name),
                name.len().to_string(),
                "-1".to_string(),
            ],
            JsonPart::FieldNamed(name) => {
                let [ptr, len] = [(); 2].map(|()| self.new_temp());
                for (index, part) in [&ptr, &len].into_iter().enumerate() {
                    lines.push(format!(
                        "  {part} = extractvalue {SLICE_TYPE} {name}, {index}"
                    ));
                }
                [ptr, len, "-1".to_string()]
            }
            JsonPart::Key(key) => {
                let [ptr, len] =
                    [0, 1].map(|part| self.push_part(&LType::String, key, part, lines));
                [ptr, len, "-1".to_string()]
            }
            JsonPart::Item(index) => ["null".to_string(), "0".to_string(), index.to_string()],
        };
        let function = self.json_error_in_fn(&error_ty);
        let [code, placed] = [(); 2].map(|()| self.new_temp());
        lines.extend([
            format!("  {code} = load i64, i64* %code"),
            format!(
                "  {placed} = call i64 @{function}(i64 {code}, {}* %error, i8* {ptr}, i64 {len}, i64 {index})",
                llvm_type(&error_ty)
            ),
            format!("  store i64 {placed}, i64* %code"),
            "  br label %finish".to_string(),
        ]);
    }

    fn json_name_constant(&mut self, name: &str) -> String {
        let key = format!("json name {name:?}");
        if let Some(constant) = self.memory_ops_globals.get(&key) {
            return constant.clone();
        }
        let constant = self.text_constant(name);
        self.memory_ops_globals.insert(key, constant.clone());
        constant
    }

    /// `define i64 @f(i64 %code, E* %error, i8* %name, i64 %len, i64 %index)`: puts the
    /// part in front of the path of the error. `%index` is -1 for a part with a name.
    /// Returns the new number of the error, which is a value in `%error` then. An error
    /// without a path stays as it is.
    fn json_error_in_fn(&mut self, error_ty: &LType) -> String {
        let key = "json error in".to_string();
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return name.clone();
        }
        let name = "aic_json_error_in".to_string();
        self.memory_ops_globals.insert(key, name.clone());
        let LType::Enum(layout) = error_ty else {
            self.refuse_json(error_ty);
            return name;
        };
        self.declare_runtime("declare void @aic_rt_json_path(i8*, i8*, i64, i64, i8*, i64)");
        let release = self.memory_glue(GlueKind::Release, &LType::String);
        let llvm_ty = llvm_type(error_ty);
        let mut lines = vec![
            format!(
                "define internal i64 @{name}(i64 %code, {llvm_ty}* %error, i8* %name, i64 %len, i64 %index) cold noinline {{"
            ),
            "entry:".to_string(),
            format!("  %new_slot = alloca {TEXT_TYPE}"),
        ];
        lines.push("  switch i64 %code, label %same [".to_string());
        lines.push(format!("    i64 {HAS_ERROR}, label %value"));
        let with_path: Vec<_> = (layout.variants.iter().enumerate())
            .filter_map(|(index, variant)| Some((index, variant, variant.payload.as_ref()?)))
            .collect();
        let numbers: Vec<_> = JSON_ERRORS
            .iter()
            .filter_map(|(code, name)| {
                let mut variants = with_path.iter();
                let (index, ..) = variants.find(|(_, variant, _)| variant.name == *name)?;
                Some((*code, *index))
            })
            .collect();
        for (code, _) in &numbers {
            lines.push(format!("    i64 {code}, label %make_{code}"));
        }
        lines.extend([
            "  ]".to_string(),
            "same:".to_string(),
            "  ret i64 %code".to_string(),
        ]);
        for (code, index) in numbers {
            lines.extend([
                format!("make_{code}:"),
                format!("  %error_{code} = insertvalue {llvm_ty} zeroinitializer, i32 {index}, 0"),
                format!("  store {llvm_ty} %error_{code}, {llvm_ty}* %error"),
                "  br label %value".to_string(),
            ]);
        }
        lines.extend([
            "value:".to_string(),
            format!("  %whole = load {llvm_ty}, {llvm_ty}* %error"),
            format!("  %tag = extractvalue {llvm_ty} %whole, 0"),
            "  switch i32 %tag, label %same [".to_string(),
        ]);
        for (index, ..) in &with_path {
            lines.push(format!("    i32 {index}, label %path_{index}"));
        }
        lines.push("  ]".to_string());
        let mut places = Vec::new();
        for (index, _, payload) in with_path {
            lines.push(format!("path_{index}:"));
            let mut place = self.push_place_of_part(error_ty, "%error", index + 1, &mut lines);
            // The path is the first one of two values.
            if *payload != LType::String {
                place = self.push_place_of_part(payload, &place, 0, &mut lines);
            }
            lines.push("  br label %add".to_string());
            places.push(format!("[ {place}, %path_{index} ]"));
        }
        let raw = "%new_raw";
        lines.extend([
            "add:".to_string(),
            format!("  %path = phi {TEXT_TYPE}* {}", places.join(", ")),
            format!("  %old = load {TEXT_TYPE}, {TEXT_TYPE}* %path"),
        ]);
        let [rest, rest_len] =
            [0, 1].map(|part| self.push_part(&LType::String, "%old", part, &mut lines));
        lines.extend([
            format!("  {raw} = bitcast {TEXT_TYPE}* %new_slot to i8*"),
            format!(
                "  call void @aic_rt_json_path(i8* {raw}, i8* %name, i64 %len, i64 %index, i8* {rest}, i64 {rest_len})"
            ),
            format!("  %new = load {TEXT_TYPE}, {TEXT_TYPE}* %new_slot"),
            format!("  store {TEXT_TYPE} %new, {TEXT_TYPE}* %path"),
            format!("  call void @{release}({TEXT_TYPE} %old)"),
            format!("  ret i64 {HAS_ERROR}"),
            "}".to_string(),
        ]);
        self.deferred_fn_defs.push(lines);
        name
    }
}
