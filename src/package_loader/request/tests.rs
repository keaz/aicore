use super::*;
use crate::driver::{run_frontend_with_sources, run_on_compiler_stack, FrontendOptions};
use crate::package_workflow::generate_and_write_lockfile;
use tempfile::TempDir;

fn put(path: PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn app(entries: usize, unused: usize, reached: usize) -> TempDir {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    put(root.join("liyana.toml"), "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n[dependencies]\nlib = { path = \"lib\" }\n");
    put(
        root.join("lib/liyana.toml"),
        "[package]\nname = \"lib\"\nmain = \"src/part0.liy\"\n",
    );
    for i in 0..entries {
        let name = if i == 0 {
            "main".into()
        } else {
            format!("extra{i}")
        };
        put(
            root.join(format!("src/{name}.liy")),
            &format!("module app.{name};\nimport lib.p0;\nfn main() -> Int {{ p0.answer0() }}\n"),
        );
    }
    for i in 0..reached {
        let next = i + 1;
        let (import, value) = if next == reached {
            (String::new(), "7".into())
        } else {
            (
                format!("import lib.p{next};"),
                format!("p{next}.answer{next}()"),
            )
        };
        put(root.join(format!("lib/src/part{i}.liy")), &format!(
            "/* module wrong; */\nmodule lib.p{i};\n{import}\npub fn answer{i}() -> Int {{ {value} }}\n"));
    }
    for i in 0..unused {
        let body: String = (0..100)
            .map(|j| format!("fn g{j}() -> Int {{ {j} }}\n"))
            .collect();
        put(
            root.join(format!("lib/src/unused{i}.liy")),
            &format!("module lib.other{i};\n{body}"),
        );
    }
    project
}

/// Count unique full trees and their serialized bytes independently from
/// the names in the index. Retained AST size must be independent of unused bodies.
#[test]
fn unrelated_bodies_are_never_parsed_or_kept_for_later_entries() {
    for entries in [1, 11] {
        for reached in [1, 8] {
            let mut sizes = BTreeSet::new();
            for unused in [0, 25, 50, 100] {
                let project = app(entries, unused, reached);
                let mut request = LoadRequest::new(&ON_DISK);
                crate::package_check::check_package(project.path(), &ON_DISK, |file| {
                    let result = request.load_entry(file, LoadOptions::default())?;
                    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
                    assert_eq!(result.parsed_module_count, reached + 1);
                    Ok(result.module_files)
                })
                .unwrap();
                assert_eq!(request.contexts.len(), 1);
                let context = request.contexts.values().next().unwrap();
                assert_eq!(context.dependencies.len(), unused + reached);
                let trees = request.shared.as_ref().unwrap();
                assert_eq!(trees.len(), entries + reached);
                let bytes: usize = trees
                    .values()
                    .map(|it| serde_json::to_vec(&it.program).unwrap().len())
                    .sum();
                sizes.insert(bytes);
                eprintln!("entries={entries} reachable={reached} unused={unused} parsed={} ast_bytes={bytes}",trees.len());
            }
            assert_eq!(sizes.len(), 1);
        }
    }
}

#[test]
fn request_reuses_syntax_but_each_entry_keeps_its_own_ids_and_locations() {
    run_on_compiler_stack("declaration index", || {
        let project = app(2, 1, 2);
        let root = project.path().canonicalize().unwrap();
        let main = root.join("src/main.liy");
        let extra = root.join("src/extra1.liy");
        let part = root.join("lib/src/part1.liy");
        let overlay = Sources::from([
            (
                extra.clone(),
                "module app.extra;\nimport lib.p0;\nfn main() -> Int { p0.answer0() }\n".into(),
            ),
            (
                part.clone(),
                "\n\nmodule lib.p1;\npub fn answer1() -> Int { \"bad\" }\n".into(),
            ),
        ]);
        for sources in [&ON_DISK, &overlay, &ON_DISK] {
            let mut request = LoadRequest::new(sources);
            for file in [&extra, &main, &extra] {
                let fresh =
                    run_frontend_with_sources(file, FrontendOptions::default(), sources).unwrap();
                let warm = request.frontend(file, FrontendOptions::default()).unwrap();
                assert_eq!(
                    warm.diagnostics.is_empty(),
                    sources.is_empty(),
                    "{:?}",
                    warm.diagnostics
                );
                assert_eq!(
                    serde_json::to_value(&warm.diagnostics).unwrap(),
                    serde_json::to_value(&fresh.diagnostics).unwrap()
                );
                assert_eq!(
                    serde_json::to_value(&warm.ir).unwrap(),
                    serde_json::to_value(&fresh.ir).unwrap()
                );
                assert_eq!(warm.module_files, fresh.module_files);
                assert_eq!(warm.item_modules, fresh.item_modules);
            }
            assert_eq!(request.shared.unwrap().len(), 4);
        }
    })
    .unwrap();
}

#[test]
fn only_a_reached_duplicate_reports_its_span_even_for_an_unsaved_new_file() {
    let project = app(1, 1, 1);
    let root = project.path().canonicalize().unwrap();
    let duplicate = root.join("lib/src/z.liy");
    let source = "/* module lib.bogus; */\nmodule lib.p0;\n";
    let sources = Sources::from([
        (duplicate.clone(), source.into()),
        (
            root.join("lib/src/other.liy"),
            "module lib.other0;\nfn invalid(".into(),
        ),
    ]);
    let mut request = LoadRequest::new(&sources);
    for _ in 0..2 {
        let result = request.load_entry(&root, LoadOptions::default()).unwrap();
        let dup: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| d.code == "E2105")
            .collect();
        assert_eq!(dup.len(), 1, "{:?}", result.diagnostics);
        let span = &dup[0].spans[0];
        assert_eq!(Path::new(&span.file), duplicate);
        assert_eq!(span.start, source.find("lib.p0").unwrap());
        assert_eq!(result.parsed_module_count, 3);
    }
    assert_eq!(request.shared.unwrap().len(), 3);
}

#[test]
fn a_locked_offline_root_is_separate_and_cycle_errors_repeat() {
    let project = app(1, 2, 2);
    let root = project.path();
    put(
        root.join("lib/src/part1.liy"),
        "module lib.p1;\nimport lib.p0;\npub fn answer1() -> Int { 7 }\n",
    );
    generate_and_write_lockfile(root).unwrap();
    let mut request = LoadRequest::new(&ON_DISK);
    for offline in [false, true, false, true] {
        let options = LoadOptions { offline };
        let fresh = load_entry_with_options(root, options).unwrap();
        let warm = request.load_entry(root, options).unwrap();
        assert_eq!(
            warm.diagnostics
                .iter()
                .filter(|d| d.code == "E2103")
                .count(),
            1
        );
        assert_eq!(
            serde_json::to_value(warm.diagnostics).unwrap(),
            serde_json::to_value(fresh.diagnostics).unwrap()
        );
        assert_eq!(warm.module_order, fresh.module_order);
        assert_eq!(warm.module_files, fresh.module_files);
    }
    assert_eq!(request.contexts.len(), 2);
}

#[test]
fn header_paths_and_ranges_use_the_parser_even_with_comments() {
    let sources = [
        "/// module lib.wrong;\nmodule lib /* .missing */.right; import std.io; fn a() { }",
        "/* test */ module lib.right; import lib.p; import lib.q;\nfn broken(",
        "import lib.a; import lib.b; fn main() -> Int { 0 }",
        "fn plain() { }",
        "module lib.right\npub fn answer() -> Int { 5 }",
        "module lib.right; import std.io\nfn main() -> Int { 0 }",
    ];
    for text in sources {
        let actual = parser::declarations(text).unwrap();
        let program = parser::parse(text, "").0.unwrap();
        assert_eq!(
            serde_json::to_value(actual).unwrap(),
            serde_json::to_value((program.module, program.imports)).unwrap()
        );
    }
    assert!(parser::declarations("module bad.;").is_none());
}

#[test]
fn the_last_entry_releases_the_trees_before_merging() {
    for entries in [1, 11] {
        let project = app(entries, 5, 2);
        let mut request = LoadRequest::new(&ON_DISK);
        let mut seen = 0;
        crate::package_check::check_package_entries(project.path(), &ON_DISK, |file, last| {
            seen += 1;
            assert_eq!(last, seen == entries);
            if last {
                request.last_entry();
            }
            let result = request.load_entry(file, LoadOptions::default())?;
            assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
            assert_eq!(request.shared.as_ref().unwrap().is_empty(), last);
            assert_eq!(result.module_files.len(), 3);
            Ok(result.module_files)
        })
        .unwrap();
        assert_eq!(seen, entries);
    }
}
