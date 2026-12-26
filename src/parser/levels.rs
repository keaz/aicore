//! The limit for the depth of a program.
//!
//! The parser and all that comes after it call themselves for each level of the tree of a
//! program. So the depth of the tree says how much stack they need, and a tree without a
//! limit ends the compiler with a crash. The threads that run the compiler have a stack for
//! [`MOST_LEVELS`], also in a build without optimization (see
//! [`crate::driver::COMPILER_THREAD_STACK_BYTES`]).

use super::Parser;
use crate::diagnostics::Diagnostic;
use crate::span::Span;

/// The most levels that a program can have. Brackets, blocks, types, patterns and operators
/// in others are one level each, and so is each part of a chain such as `a + b + c` or
/// `x.a().b()`, because the tree has the start of the chain at its deepest place.
pub const MOST_LEVELS: usize = 2_000;

/// The most levels of blocks. Each has its own names, so blocks in others need
/// more memory than other levels. The
/// blocks of an `else if` chain are not in each other.
pub const MOST_BLOCK_LEVELS: usize = 500;

/// The most levels of loops. With two rounds each, a program with more would never end, and
/// what a round of the innermost loop reads can go through each of them.
pub const MOST_LOOP_LEVELS: usize = 64;

/// The most levels that a type can have. The checker compares the text of types, and reads
/// it again for each part.
pub const MOST_TYPE_LEVELS: usize = 256;

/// The levels around the token that the parser reads, and the ones that it has read.
#[derive(Debug, Default)]
pub(super) struct Levels {
    /// How many levels are around the current token.
    pub open: usize,
    /// How many of them are types.
    pub open_types: usize,
    /// How many blocks are around the current token.
    pub open_blocks: usize,
    /// How many of them are the body of a loop.
    pub open_loops: usize,
    /// The levels of the deepest part that is finished at the current level.
    pub height: usize,
    /// Set when the program has too many levels. The parser stops then.
    pub too_deep: Option<TooDeep>,
}

/// What has too many levels.
#[derive(Debug, Clone, Copy)]
pub(super) enum Deep {
    Code,
    Blocks,
    Loops,
    Type,
}

/// The place where a program gets too deep.
#[derive(Debug, Clone, Copy)]
pub(super) struct TooDeep {
    pub at: Span,
    pub what: Deep,
    /// The number of diagnostics before it.
    pub diagnostics: usize,
}

impl TooDeep {
    pub fn error(self, file: &str) -> Diagnostic {
        let (message, help) = match self.what {
            Deep::Code => (
                format!("the code has more than {MOST_LEVELS} levels here"),
                "each bracket, block or operator inside another is a level, and so is each part of a chain such as `a + b + c`: put a part of the code into a `let` or into a function of its own",
            ),
            Deep::Blocks => (
                format!("more than {MOST_BLOCK_LEVELS} blocks are open here, each inside the one before"),
                "put a part of the code into a function of its own",
            ),
            Deep::Loops => (
                format!("more than {MOST_LOOP_LEVELS} loops are open here, each inside the one before"),
                "put the inner loops into a function of their own",
            ),
            Deep::Type => (
                format!("a type has more than {MOST_TYPE_LEVELS} levels here"),
                "a `struct` has a name of its own, whatever is in it: use one for a part of the type",
            ),
        };
        Diagnostic::error("E1381", message, file, self.at).with_help(help)
    }
}

impl Parser<'_> {
    /// Parses something that is one level deeper than what is around it.
    pub(super) fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let before = std::mem::take(&mut self.levels.height);
        self.levels.open += 1;
        self.check_levels();
        let parsed = parse(self);
        self.levels.open -= 1;
        self.levels.height = before.max(self.levels.height + 1);
        parsed
    }

    /// The same for a type.
    pub(super) fn nested_type<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Option<T>,
    ) -> Option<T> {
        self.levels.open_types += 1;
        let parsed = self.nested(parse);
        self.levels.open_types -= 1;
        parsed
    }

    /// The same for a block. The expression around it is a level already.
    pub(super) fn nested_block<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Option<T>,
    ) -> Option<T> {
        self.levels.open_blocks += 1;
        self.check_levels();
        let parsed = parse(self);
        self.levels.open_blocks -= 1;
        parsed
    }

    /// The same for the body of a loop.
    pub(super) fn nested_loop<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Option<T>,
    ) -> Option<T> {
        self.levels.open_loops += 1;
        self.check_levels();
        let parsed = parse(self);
        self.levels.open_loops -= 1;
        parsed
    }

    /// What is finished at this level becomes a part of something: the left side of an
    /// operator, or the receiver of a call.
    pub(super) fn wrap_in_level(&mut self) {
        self.levels.height += 1;
        self.check_levels();
    }

    fn check_levels(&mut self) {
        let levels = &self.levels;
        let what = if levels.open_types > MOST_TYPE_LEVELS {
            Deep::Type
        } else if levels.open_loops > MOST_LOOP_LEVELS {
            Deep::Loops
        } else if levels.open_blocks > MOST_BLOCK_LEVELS {
            Deep::Blocks
        } else if levels.open + levels.height > MOST_LEVELS {
            Deep::Code
        } else {
            return;
        };
        if levels.too_deep.is_none() {
            self.levels.too_deep = Some(TooDeep {
                at: self.current_span(),
                what,
                diagnostics: self.diagnostics.len(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::run_on_compiler_stack;
    use crate::parser::parse;

    /// The code and message of each error of `fn f() -> Int { <code> }`.
    fn errors(code: String) -> Vec<String> {
        let source = format!("fn f() -> Int {{ {code} }}");
        let found = run_on_compiler_stack("deep", || parse(&source, "deep.aic").1);
        let found = found.expect("a thread").into_iter();
        found
            .map(|it| format!("{} {}", it.code, it.message))
            .collect()
    }

    fn within(open: &str, count: usize, code: &str, close: &str) -> String {
        format!("{}{code}{}", open.repeat(count), close.repeat(count))
    }

    const CODE: &str = "E1381 the code has more than 2000 levels here";

    #[test]
    fn each_part_of_a_chain_is_a_level() {
        // The first operand is in an expression, which is a level too.
        assert!(errors(format!("a{}", " + a".repeat(MOST_LEVELS - 2))).is_empty());
        assert_eq!(errors(format!("a{}", " + a".repeat(MOST_LEVELS))), [CODE]);
    }

    #[test]
    fn parts_beside_each_other_do_not_add_up() {
        let part = within("(", 900, "a", ")");
        assert!(errors(vec![part; 4].join(" + ")).is_empty());
        assert!(errors("if a { 1 } else ".repeat(900) + "{ 2 }").is_empty());
        assert!(errors("if a { 1 }; while a { 2; }; ".repeat(3_000) + "1").is_empty());
    }

    #[test]
    fn blocks_loops_and_types_have_a_limit_of_their_own() {
        let blocks = |count| errors(within("{ ", count, "a", " }"));
        assert!(blocks(MOST_BLOCK_LEVELS - 1).is_empty());
        let message = "E1381 more than 500 blocks are open here, each inside the one before";
        assert_eq!(blocks(MOST_BLOCK_LEVELS), [message]);

        let loops = |count| errors(within("while a { ", count, "b;", " };") + " a");
        assert!(loops(MOST_LOOP_LEVELS).is_empty());
        let message = "E1381 more than 64 loops are open here, each inside the one before";
        assert_eq!(loops(MOST_LOOP_LEVELS + 1), [message]);

        let ty = |count| {
            errors(format!(
                "let a: {} = b; a",
                within("Vec[", count, "Int", "]")
            ))
        };
        assert!(ty(MOST_TYPE_LEVELS - 1).is_empty());
        assert_eq!(
            ty(MOST_TYPE_LEVELS),
            ["E1381 a type has more than 256 levels here"]
        );
    }

    #[test]
    fn the_parser_stops_at_the_limit() {
        // Without the limit, each bracket that nothing closes would be an error.
        assert_eq!(errors("(".repeat(MOST_LEVELS + 50) + " ] }"), [CODE]);
    }

    #[test]
    fn the_code_in_a_template_has_the_levels_around_it() {
        let template = |inner| format!("f\"{{{}}}\"", within("(", inner, "a", ")"));
        let code = |outer, inner| errors(within("(", outer, &template(inner), ")"));
        assert!(code(900, 900).is_empty());
        assert_eq!(code(1_500, 900), [CODE]);
    }
}
