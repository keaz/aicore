//! What `std` offers for a name that a program does not have (DIAG-T7, #552).
//!
//! The functions come from the files of the `std` that the compiler was built with, so the
//! help never names one that does not exist. A module is parsed when a help needs it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use crate::ast::{self, Visibility};
use crate::std_policy;

/// A public function of `std`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StdFunction {
    /// `std.map`
    pub module: &'static str,
    pub name: String,
    /// The types of the parameters.
    pub params: Vec<String>,
    /// Its type parameters.
    pub generics: Vec<String>,
    /// The type of its result.
    pub result: String,
    /// `contains_key[K, V](m: Map[K, V], key: K) -> Bool`
    pub signature: String,
}

/// A function to call in place of an unknown one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    pub function: &'static StdFunction,
    /// It does the same with the same arguments. If not, it is a near one.
    pub is_same: bool,
}

type Names = &'static [&'static str];

/// The usual names of other languages for the functions of `std`: the module, the
/// function, the names for the same function, and the names for one that is near. A near
/// one has other arguments, another unit or another result, or the name has several
/// meanings. The names come from the languages and their standard libraries: a name of
/// another library, a framework or a product does not belong here.
#[rustfmt::skip]
const NAMES: &[(&str, &str, Names, Names)] = &[
    ("vec", "vec_len", &["len", "length", "size"], &[]),
    ("vec", "push", &["add", "push_back", "append_one"], &[]),
    ("vec", "pop", &["pop_back"], &[]),
    ("vec", "contains", &["includes", "has", "member"], &[]),
    ("vec", "get", &["at", "nth"], &[]),
    ("vec", "remove_at", &["remove", "erase"], &[]),
    ("vec", "append", &["extend", "concat", "append_all", "extend_from_slice"], &[]),
    ("vec", "reverse", &["reversed"], &[]),
    ("vec", "index_of", &["find_index", "position"], &[]),
    ("vec", "is_empty", &["empty"], &[]),
    ("vec", "first", &["front", "head"], &[]),
    ("vec", "last", &["back"], &[]),
    ("vec", "slice", &["sublist", "subvec", "subarray"], &[]),
    ("vec", "any", &["some"], &[]),
    ("vec", "all", &["every"], &[]),
    ("vec", "map_vec", &["map"], &[]),
    ("vec", "filter_vec", &["filter"], &[]),
    ("vec", "fold_vec", &["fold"], &["reduce", "inject"]),
    ("vec", "sort", &["sorted", "sort_with"], &["sort_by", "sort_by_key"]),
    ("vec", "new_vec", &["new", "create", "make"], &[]),
    ("vec", "new_vec_with_capacity", &["with_capacity"], &[]),
    ("map", "contains_key", &["has", "has_key", "contains", "exists"], &[]),
    ("map", "insert", &["put", "set", "add"], &[]),
    ("map", "remove", &["delete", "erase", "del"], &[]),
    ("map", "size", &["len", "length", "count"], &[]),
    ("map", "keys", &["keys_of", "get_keys", "key_set"], &[]),
    ("map", "values", &["get_values", "vals"], &[]),
    ("map", "entries", &["items", "pairs"], &[]),
    ("map", "get", &["lookup"], &[]),
    ("map", "new_map", &["new", "create", "make", "empty"], &[]),
    ("set", "has", &["contains", "includes", "member"], &[]),
    ("set", "add", &["insert", "put"], &[]),
    ("set", "discard", &["remove", "delete", "erase"], &[]),
    ("set", "set_size", &["len", "length", "size", "count"], &[]),
    ("set", "to_vec", &["values", "items", "to_list"], &[]),
    ("set", "union", &["merge"], &[]),
    ("set", "intersection", &["intersect"], &[]),
    ("set", "difference", &["diff", "minus", "subtract"], &[]),
    ("set", "new_set", &["new", "create", "make", "empty"], &[]),
    ("deque", "deque_len", &["len", "length", "size"], &[]),
    ("deque", "push_back", &["push", "append", "add"], &[]),
    ("deque", "push_front", &["append_left", "prepend"], &[]),
    ("deque", "pop_front", &["pop_left", "popleft", "shift"], &[]),
    ("deque", "pop_back", &["pop"], &[]),
    ("deque", "new_deque", &["new", "create", "make", "empty"], &[]),
    ("string", "len", &["length", "size"], &[]),
    ("string", "contains", &["includes", "has", "contains_str"], &[]),
    ("string", "to_upper", &["upper", "to_uppercase", "uppercase", "to_upper_case"], &[]),
    ("string", "to_lower", &["lower", "to_lowercase", "lowercase", "to_lower_case"], &[]),
    ("string", "trim", &["strip"], &[]),
    ("string", "trim_start", &["lstrip", "trim_left"], &[]),
    ("string", "trim_end", &["rstrip", "trim_right"], &[]),
    ("string", "starts_with", &["startswith", "has_prefix"], &[]),
    ("string", "ends_with", &["endswith", "has_suffix"], &[]),
    ("string", "index_of", &["find", "index", "position"], &[]),
    ("string", "last_index_of", &["rfind", "last_index"], &[]),
    ("string", "substring", &["slice"], &["substr"]),
    ("string", "replace", &["replace_all", "gsub"], &[]),
    ("string", "join", &["join_all", "implode"], &["concat_all"]),
    ("string", "char_at", &["at", "nth"], &[]),
    ("string", "is_empty", &["empty"], &[]),
    ("string", "string_to_bytes", &["to_bytes", "as_bytes", "encode"], &[]),
    ("string", "bytes_to_string", &["from_bytes", "from_utf8", "decode"], &[]),
    ("string", "parse_int", &["to_int", "atoi", "str_to_int", "string_to_int", "parse_i64"],
        &["int", "stoi", "parse"]),
    ("string", "parse_float", &["to_float", "atof", "str_to_float", "string_to_float", "parse_f64"],
        &["float"]),
    ("string", "int_to_string", &["itoa", "from_int", "int_to_str"], &[]),
    ("string", "float_to_string", &["from_float", "float_to_str", "ftoa"], &[]),
    ("math", "pow", &["power"], &[]),
    ("math", "sqrt", &["square_root"], &[]),
    ("math", "log", &["ln"], &[]),
    ("math", "ceil", &["ceiling"], &[]),
    ("math", "rem", &["fmod", "remainder"], &[]),
    ("math", "abs_float", &["fabs"], &[]),
    ("math", "min_float", &["fmin"], &[]),
    ("math", "max_float", &["fmax"], &[]),
    ("fs", "read_text", &[], &["read_file", "read", "read_to_string", "read_all", "load"]),
    ("fs", "write_text", &[], &["write_file", "write", "save"]),
    ("fs", "append_text", &[], &["append_file", "append"]),
    ("fs", "open_read", &[], &["open"]),
    ("fs", "delete", &["remove", "unlink", "rm", "remove_file", "delete_file"], &[]),
    ("fs", "exists", &["file_exists", "path_exists"], &[]),
    ("fs", "list_dir", &["read_dir", "readdir", "listdir", "ls"], &[]),
    ("fs", "mkdir", &["create_dir", "make_dir"], &[]),
    ("fs", "mkdir_all", &["create_dir_all", "makedirs", "make_dirs"], &[]),
    ("fs", "rmdir", &["remove_dir"], &[]),
    ("fs", "move", &["rename", "mv", "move_file"], &[]),
    ("fs", "copy", &["cp", "copy_file"], &[]),
    ("fs", "metadata", &["stat"], &[]),
    ("fs", "walk_dir", &["walk"], &[]),
    ("json", "stringify", &["dumps", "to_string", "serialize"], &[]),
    ("json", "parse", &["loads", "deserialize", "from_string", "parse_json"], &["load"]),
    ("json", "encode", &["to_json", "to_value"], &[]),
    ("json", "decode_with", &[], &["from_json", "decode"]),
    ("json", "object_get", &["get", "get_field"], &[]),
    ("json", "object_set", &["set", "set_field"], &[]),
    ("json", "object_keys", &["keys"], &[]),
    ("json", "object_values", &["values"], &[]),
    ("json", "object_empty", &["new_object", "empty_object"], &[]),
    ("json", "array_items", &[], &["items", "to_vec"]),
    ("json", "encode_null", &["null"], &[]),
    ("time", "now_ms", &["now_millis", "current_time_millis", "unix_ms"], &["now", "time", "timestamp"]),
    ("time", "sleep_ms", &["sleep_millis"], &["sleep", "delay"]),
    ("env", "get", &["getenv", "get_env", "var"], &[]),
    ("env", "set", &["setenv", "set_env", "set_var", "putenv"], &[]),
    ("env", "cwd", &["getcwd", "current_dir", "pwd"], &[]),
    ("env", "args", &["argv", "get_args"], &[]),
    ("env", "home_dir", &["home"], &[]),
    ("env", "exit", &["quit"], &[]),
    ("io", "read_line", &["readline", "gets", "scanln", "read_string"], &["input"]),
    ("io", "prompt", &[], &["input"]),
    ("rand", "random_int", &["rand", "random", "next_int"], &[]),
    ("rand", "random_range", &["rand_range", "randrange"], &["randint"]),
    ("rand", "seed", &["srand", "set_seed"], &[]),
    ("proc", "run", &["exec", "system", "shell"], &[]),
    ("proc", "spawn", &["popen"], &[]),
    ("proc", "kill", &["terminate"], &[]),
    ("path", "basename", &["base", "file_name", "filename"], &[]),
    ("path", "dirname", &["dir", "parent"], &[]),
    ("path", "extension", &["ext", "extname"], &[]),
    ("path", "is_abs", &["is_absolute"], &[]),
    ("regex", "is_match", &["matches", "test"], &[]),
    ("regex", "compile", &["new"], &[]),
    ("box", "new_box", &["new", "make_unique"], &[]),
    ("concurrent", "try_spawn", &[], &["go", "thread", "spawn", "spawn_thread", "create_thread"]),
    (
        "concurrent",
        "try_spawn_with_stack",
        &["try_spawn_stack", "spawn_with_stack", "spawn_with_stack_size", "with_stack_size"],
        &["stack_size"],
    ),
    ("concurrent", "try_channel", &[], &["channel", "chan", "make_channel"]),
    ("testing", "assert_eq", &["assert_equal", "assert_equals"], &[]),
    ("testing", "assert_ne", &["assert_not_equal"], &[]),
    ("testing", "assert", &["assert_true"], &[]),
];

/// A name for several functions of a module, one for each type of the first argument. For
/// another type the last one is the nearest.
struct ByType {
    module: &'static str,
    names: Names,
    /// Names for a function that is near.
    near: Names,
    functions: &'static [(&'static str, &'static str)],
}

#[rustfmt::skip]
const BY_TYPE: &[ByType] = &[
    ByType { module: "io", names: &["println", "puts", "print_line", "log", "writeln", "print_ln"], near: &[],
        functions: &[("Int", "println_int"), ("Bool", "println_bool"), ("String", "println_str")] },
    ByType { module: "io", names: &["print", "write", "echo"], near: &[],
        functions: &[("Int", "print_int"), ("Float", "print_float"), ("Bool", "print_bool"), ("String", "print_str")] },
    // No function ends the line on the error output.
    ByType { module: "io", names: &["eprint"], near: &["eprintln", "error"],
        functions: &[("Int", "eprint_int"), ("String", "eprint_str")] },
    ByType { module: "string", names: &["to_string", "str", "string", "to_str"], near: &[],
        functions: &[("Float", "float_to_string"), ("Bool", "bool_to_string"), ("Int", "int_to_string")] },
    ByType { module: "math", names: &["abs"], near: &[], functions: &[("Float", "abs_float"), ("Int", "abs")] },
    ByType { module: "math", names: &["min"], near: &[], functions: &[("Float", "min_float"), ("Int", "min")] },
    ByType { module: "math", names: &["max"], near: &[], functions: &[("Float", "max_float"), ("Int", "max")] },
];

/// The values of other languages: the name, the one of AICore, and whether it is the same
/// in each program.
pub const VALUES: &[(&str, &str, bool)] = &[
    ("True", "true", true),
    ("TRUE", "true", true),
    ("False", "false", true),
    ("FALSE", "false", true),
    ("nil", "None", false),
    ("null", "None", false),
    ("NULL", "None", false),
    ("nullptr", "None", false),
    ("undefined", "None", false),
    ("this", "self", true),
];

/// The types of other languages, with the ones of AICore for the same values.
#[rustfmt::skip]
pub(crate) const TYPES: &[(&str, Names)] = &[
    ("Int8", &["i8", "I8", "sbyte"]),
    ("Int16", &["i16", "I16", "short"]),
    ("Int32", &["i32", "I32"]),
    ("Int64", &["i64", "I64", "long", "Long"]),
    ("Int128", &["i128", "I128"]),
    ("UInt8", &["u8", "U8", "byte", "Byte"]),
    ("UInt16", &["u16", "U16", "ushort"]),
    ("UInt32", &["u32", "U32"]),
    ("UInt64", &["u64", "U64", "ulong"]),
    ("UInt128", &["u128", "U128"]),
    ("ISize", &["isize"]),
    ("USize", &["usize"]),
    ("UInt", &["uint"]),
    ("Float32", &["f32", "F32"]),
    ("Float64", &["f64", "F64", "double", "Double"]),
    ("Int", &["int", "integer", "Integer"]),
    ("Float", &["float"]),
    ("Bool", &["bool", "boolean", "Boolean"]),
    ("String", &["str", "string", "Str"]),
    ("Char", &["char", "rune", "Character"]),
    ("()", &["Unit", "unit", "void", "Void"]),
    ("Vec", &["List", "Array", "list", "vector", "Vector", "ArrayList", "MutableList", "Slice"]),
    ("Map", &["HashMap", "Dict", "Dictionary", "dict", "map", "BTreeMap", "TreeMap", "MutableMap"]),
    ("Set", &["HashSet", "set", "BTreeSet", "TreeSet", "MutableSet"]),
    ("Deque", &["VecDeque", "ArrayDeque", "deque"]),
    ("Option", &["Optional", "Maybe"]),
    ("Bytes", &["bytes", "Uint8Array"]),
    ("Async", &["Promise", "Awaitable", "Coroutine"]),
];

/// The types of other languages without one that has the same values.
const NEAR_TYPES: &[(Names, &str)] = &[
    (
        &["number", "Number", "num"],
        "`Int` is the type of whole numbers, and `Float` of numbers with a fraction",
    ),
    (
        &["any", "Any", "object", "Object", "unknown", "dynamic"],
        "each value has one type: write a type parameter, `fn f[T](x: T)`, or an `enum` for one of several types",
    ),
];

/// The type for one of another language: `Int` for `int`.
pub fn type_named(name: &str) -> Option<&'static str> {
    let row = TYPES.iter().find(|(_, names)| names.contains(&name))?;
    Some(row.0)
}

/// What to write for a type of another language that has no equal.
pub fn help_for_type(name: &str) -> Option<&'static str> {
    let row = NEAR_TYPES.iter().find(|(names, _)| names.contains(&name))?;
    Some(row.1)
}

/// Methods of other languages without a function that does the same: the type, the names,
/// and what to write.
pub const METHODS: &[(&str, Names, &str)] = &[
    (
        "Option",
        &["unwrap", "expect", "value", "force"],
        "`Option` has no `unwrap`; use `unwrap_or(fallback)` or `match` on `Some`/`None`",
    ),
    (
        "Result",
        &["unwrap", "expect", "value", "unwrap_err"],
        "`Result` has no `unwrap`; use `unwrap_or(fallback)`, `?` or `match` on `Ok`/`Err`",
    ),
];

/// The names of other languages for a module of `std`.
#[rustfmt::skip]
const MODULES: &[(&str, &[&str])] = &[
    ("math", &["Math", "cmath"]),
    ("json", &["JSON"]),
    ("string", &["strings", "strconv", "String"]),
    ("vec", &["slices", "Array", "List", "Vec", "vector", "list"]),
    ("map", &["maps", "Map", "HashMap", "BTreeMap", "dict"]),
    ("deque", &["Deque", "VecDeque"]),
    ("box", &["Box", "Rc", "Arc"]),
    ("set", &["Set", "HashSet", "BTreeSet"]),
    ("rand", &["random", "Random"]),
    ("env", &["os", "sys", "process", "System"]),
    ("fs", &["file", "File", "files", "Files", "ioutil", "os"]),
    ("proc", &["subprocess", "Command"]),
    ("concurrent", &["thread", "threading", "sync"]),
    ("io", &["console", "fmt", "stdio", "Console"]),
    ("time", &["Date", "datetime", "Instant"]),
    ("regex", &["re", "Regex", "RegExp", "regexp"]),
    ("path", &["filepath", "Path"]),
];

/// The modules, `std.map`, with the text of each.
fn sources() -> &'static BTreeMap<&'static str, &'static str> {
    static SOURCES: OnceLock<BTreeMap<&str, &str>> = OnceLock::new();
    SOURCES.get_or_init(|| {
        let of_file = |(_, text): &(&'static str, &'static str)| {
            let line = text.lines().find(|line| line.starts_with("module "))?;
            let name = line.strip_prefix("module ")?.trim_end();
            Some((name.trim_end_matches(';').trim(), *text))
        };
        crate::toolchain::STD_FILES
            .iter()
            .filter_map(of_file)
            .collect()
    })
}

/// The public functions of a module of `std` that are not deprecated. `None`: `std` has no
/// such module.
pub fn functions_of(module: &str) -> Option<&'static [StdFunction]> {
    static FUNCTIONS: OnceLock<BTreeMap<&str, OnceLock<Vec<StdFunction>>>> = OnceLock::new();
    let all = FUNCTIONS.get_or_init(|| {
        let modules = sources().keys();
        modules.map(|name| (*name, OnceLock::new())).collect()
    });
    let (module, functions) = all.get_key_value(module)?;
    Some(functions.get_or_init(|| parse(module, sources()[module])))
}

fn parse(module: &'static str, source: &str) -> Vec<StdFunction> {
    // Only the first test that asks gets here, so it is an input of none of them.
    #[cfg(test)]
    let _not_recorded = crate::port_corpus::inside();
    let (program, _) = crate::parser::parse(source, "");
    let items = program.map(|it| it.items).unwrap_or_default();
    let functions = items.iter().filter_map(|item| match item {
        ast::Item::Function(it) => Some(it),
        _ => None,
    });
    let visible = functions.filter(|it| {
        let visibility = crate::resolver::effective_visibility(module, it.visibility, &it.name);
        visibility == Visibility::Public
            && ast::decode_internal_type_alias(&it.name).is_none()
            && ast::decode_internal_const(&it.name).is_none()
            && std_policy::find_deprecated_api(module, &it.name).is_none()
    });
    let functions = visible.map(|it| StdFunction {
        module,
        name: it.name.clone(),
        params: it
            .params
            .iter()
            .map(|it| std_policy::render_type(&it.ty))
            .collect(),
        generics: it.generics.iter().map(|it| it.name.clone()).collect(),
        result: std_policy::render_type(&it.ret_type),
        signature: std_policy::render_function_signature(it),
    });
    functions.collect()
}

fn function(module: &str, name: &str) -> Option<&'static StdFunction> {
    functions_of(module)?.iter().find(|it| it.name == name)
}

/// `containsKey` as `contains_key`.
fn snake_case(name: &str) -> String {
    let mut found = String::new();
    let mut last_is_lower = false;
    for letter in name.chars() {
        if letter.is_ascii_uppercase() && last_is_lower {
            found.push('_');
        }
        last_is_lower = letter.is_ascii_lowercase() || letter.is_ascii_digit();
        found.push(letter.to_ascii_lowercase());
    }
    found
}

/// The functions of `std` that `name` means, in one module or in each. When there is none
/// with this name, the ones for a name of another language. `arg` is the type of the first
/// argument, when it is known.
pub fn answers(module: Option<&str>, name: &str, arg: Option<&str>) -> Vec<Answer> {
    let snake = snake_case(name);
    let spellings: &[&str] = match snake == name {
        true => &[name],
        false => &[name, &snake],
    };
    let of = |spelling: &&str| {
        let found = by_type(module, spelling, arg);
        let found = found.or_else(|| Some(exact(module, spelling)).filter(|it| !it.is_empty()));
        let found = found.unwrap_or_else(|| foreign(module, spelling));
        Some(found).filter(|it| !it.is_empty())
    };
    spellings.iter().find_map(of).unwrap_or_default()
}

fn by_type(module: Option<&str>, name: &str, arg: Option<&str>) -> Option<Vec<Answer>> {
    let arg = arg.map(|it| if it == "Float64" { "Float" } else { it });
    let mut rows = BY_TYPE.iter();
    let has_name = |row: &&ByType| row.names.contains(&name) || row.near.contains(&name);
    let row = rows.find(|row| is_in(module, row.module) && has_name(row))?;
    // `log(x)` alone is the one of `std.math`, but `to_string(1)` is not that of `std.bytes`.
    let is_other = |it: &Answer| {
        let is_of_row = is_in(Some(it.function.module), row.module);
        !is_of_row && arg.is_none_or(|arg| takes_first(it.function, arg))
    };
    if module.is_none() && exact(None, name).iter().any(is_other) {
        return None;
    }
    // `print` with a type that is not known.
    let own = arg.and_then(|arg| row.functions.iter().find(|(ty, _)| *ty == arg));
    let (_, right) = own.or(row.functions.last())?;
    let function = function(&format!("std.{}", row.module), right)?;
    let is_same = (own.is_some() || function.name == name) && !row.near.contains(&name);
    Some(vec![Answer { function, is_same }])
}

/// Whether the first parameter of `function` can have the type `arg`.
fn takes_first(function: &StdFunction, arg: &str) -> bool {
    let Some(param) = function.params.first() else {
        return false;
    };
    let param = param.split('[').next().unwrap_or(param);
    let param = if param == "Float64" { "Float" } else { param };
    param == arg || function.generics.iter().any(|it| it == param)
}

fn exact(module: Option<&str>, name: &str) -> Vec<Answer> {
    // Only a module with the name in its text can have the function.
    let starts = [format!("fn {name}("), format!("fn {name}[")];
    let modules = sources().iter().filter(|(of, text)| {
        module.is_none_or(|it| it == **of) && starts.iter().any(|it| text.contains(it.as_str()))
    });
    let functions = modules.filter_map(|(of, _)| function(of, name));
    let answers = functions.map(|function| Answer {
        function,
        is_same: true,
    });
    answers.collect()
}

fn foreign(module: Option<&str>, name: &str) -> Vec<Answer> {
    let rows = NAMES.iter().filter(|row| is_in(module, row.0));
    let answers = rows.filter_map(|(of, right, same, near)| {
        let is_same = same.contains(&name);
        if !is_same && !near.contains(&name) {
            return None;
        }
        let function = function(&format!("std.{of}"), right)?;
        Some(Answer { function, is_same })
    });
    answers.collect()
}

/// Whether `module` is `std.short`, or any module.
fn is_in(module: Option<&str>, short: &str) -> bool {
    module.is_none_or(|it| it.strip_prefix("std.") == Some(short))
}

/// The modules of `std` that `name` means: `math` and `Math` are `std.math`.
pub fn modules_named(name: &str) -> Vec<&'static str> {
    let named = |short: &str| {
        let module = format!("std.{short}");
        sources().get_key_value(module.as_str()).map(|(it, _)| *it)
    };
    if let Some(module) = named(name) {
        return vec![module];
    }
    let rows = MODULES.iter().filter(|(_, names)| names.contains(&name));
    rows.filter_map(|(short, _)| named(short)).collect()
}

/// The words that mean a module of `std`: the last part of its name, and the names of other
/// languages.
pub(crate) fn words_for_modules() -> Vec<&'static str> {
    let own = sources().keys().map(|module| alias_of(module));
    let foreign = MODULES.iter().flat_map(|(_, names)| names.iter().copied());
    let words: BTreeSet<&str> = own.chain(foreign).collect();
    words.into_iter().collect()
}

/// The function that makes a value of the type `name`: `map.new_map` for `Map` and `HashMap`.
pub(crate) fn constructor_of(name: &str) -> Option<String> {
    let mut modules = modules_named(name).into_iter();
    let function = modules.find_map(|module| {
        let found = answers(Some(module), "new", None);
        found.first().map(|it| it.function)
    })?;
    Some(format!("{}.{}", alias_of(function.module), function.name))
}

/// The last part of the name of a module: `map` for `std.map`.
pub fn alias_of(module: &str) -> &str {
    module.rsplit('.').next().unwrap_or(module)
}

/// The functions of `all` that are nearest to `name`, the nearest one first: first the ones
/// with the same words in the name, then a similar spelling.
pub fn nearest<'n>(name: &str, all: impl Iterator<Item = &'n str>) -> Vec<&'n str> {
    let name = snake_case(name);
    let words: Vec<&str> = name.split('_').filter(|it| it.len() > 1).collect();
    let mut found: Vec<(usize, usize, &str)> = all
        .filter_map(|other| {
            let lower = snake_case(other);
            let shared = lower.split('_').filter(|it| words.contains(it)).count();
            let distance = crate::suggest::edit_distance(&name, &lower);
            let is_near = shared > 0 || distance <= crate::suggest::distance_limit(&name);
            is_near.then_some((words.len().saturating_sub(shared), distance, other))
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    found.into_iter().take(3).map(|(_, _, it)| it).collect()
}

/// The signature of a function of `std`.
pub fn signature(module: &str, name: &str) -> Option<&'static str> {
    function(module, name).map(|it| it.signature.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(module: &str, name: &str, arg: Option<&str>) -> Vec<(String, bool)> {
        let found = answers(Some(module), name, arg);
        let found = found
            .iter()
            .map(|it| (it.function.name.clone(), it.is_same));
        found.collect()
    }

    fn one(name: &str, is_same: bool) -> Vec<(String, bool)> {
        vec![(name.to_string(), is_same)]
    }

    #[test]
    fn each_name_in_the_tables_is_a_function_that_exists() {
        for (module, right, same, near) in NAMES {
            let module = format!("std.{module}");
            // `functions_of` leaves out the deprecated ones.
            assert!(function(&module, right).is_some(), "{module}.{right}");
            for name in same.iter().chain(*near) {
                assert!(function(&module, name).is_none(), "{module}.{name} exists");
                let rows = NAMES
                    .iter()
                    .filter(|row| format!("std.{}", row.0) == module);
                let same = rows.filter(|row| row.2.contains(name)).count();
                assert!(same <= 1, "{module}.{name}");
            }
        }
        for row in BY_TYPE {
            let module = format!("std.{}", row.module);
            for (_, right) in row.functions {
                assert!(function(&module, right).is_some(), "{module}.{right}");
            }
        }
        for (_, names) in TYPES {
            for name in *names {
                let same = TYPES.iter().filter(|row| row.1.contains(name)).count();
                assert_eq!(same, 1, "{name}");
            }
        }
        for (module, names) in MODULES {
            let module = format!("std.{module}");
            assert!(functions_of(&module).is_some(), "{module}");
            for name in *names {
                assert!(modules_named(name).contains(&module.as_str()), "{name}");
            }
        }
    }

    #[test]
    fn a_name_is_looked_up_in_all_of_std() {
        let modules = |name: &str| -> Vec<&str> {
            let found = answers(None, name, None);
            found.iter().map(|it| it.function.module).collect()
        };
        assert_eq!(modules("sqrt"), ["std.math"]);
        assert_eq!(modules("assert_eq"), ["std.testing"]);
        assert!(modules("get").len() > 2, "{:?}", modules("get"));
        assert!(modules("frobnicate").is_empty());
    }

    #[test]
    fn a_name_of_another_language_has_its_function() {
        let has = one("contains_key", true);
        assert_eq!(named("std.map", "has", None), has);
        assert_eq!(named("std.map", "containsKey", None), has);
        assert_eq!(named("std.fs", "read_file", None), one("read_text", false));
        assert_eq!(named("std.fs", "readFile", None), one("read_text", false));
        assert_eq!(named("std.fs", "frobnicate", None), []);
        assert_eq!(named("std.nothing", "len", None), []);
    }

    #[test]
    fn the_type_of_the_argument_chooses_the_function() {
        let print = |arg| named("std.io", "println", arg);
        assert_eq!(print(Some("Int")), one("println_int", true));
        assert_eq!(print(Some("Float")), one("println_str", false));
        assert_eq!(print(None), one("println_str", false));
        for float in ["Float", "Float64"] {
            let right = one("print_float", true);
            assert_eq!(named("std.io", "print", Some(float)), right);
            let right = one("min_float", true);
            assert_eq!(named("std.math", "min", Some(float)), right);
        }
        assert_eq!(named("std.math", "min", None), one("min", true));
        // `std.bytes` has a `to_string` for its own type.
        let anywhere = |arg| {
            let found = answers(None, "to_string", Some(arg));
            found.iter().map(|it| it.function.name.clone()).collect()
        };
        let names: Vec<String> = anywhere("Int");
        assert_eq!(names, ["int_to_string"]);
        let names: Vec<String> = anywhere("Bytes");
        assert_eq!(names, ["to_string"]);
    }

    #[test]
    fn functions_with_a_shared_word_come_before_a_similar_spelling() {
        let all = ["temp_file", "read_text", "read_bytes", "write_text", "rad"];
        let near = nearest("read_txt", all.into_iter());
        assert_eq!(near, ["read_text", "read_bytes"]);
        assert!(nearest("xyzzy", all.into_iter()).is_empty());
    }
}
