//! Immutable overlays and frontend results for the synchronous language server.
//! Events are hints. A missing change notification must not validate disk inputs.

use std::cell::OnceCell;

use super::*;
use crate::diagnostics::Diagnostic;
use crate::driver::{has_errors, sort_diagnostics};
use crate::package_loader::{LoadRequest, SyntaxCache};
use crate::project_root::find_manifest_root;
use crate::unused_analysis::unused_variables_with_sources;

#[derive(Default)]
pub(super) struct Revisions {
    overlay: Option<(Vec<PathBuf>, Rc<Sources>)>,
    syntax: SyntaxCache,
    // Eligibility hint only. The cheap path always checks again, so a newly
    // added dependency cannot be hidden by the previous program's size.
    small: Option<PathBuf>,
    latest: Option<(String, Rc<Revision>)>,
}

struct Revision {
    front: Rc<FrontendOutput>,
    sources: Rc<Sources>,
    diagnostics: OnceCell<Rc<Vec<Diagnostic>>>,
}

impl Revision {
    fn diagnostics(&self) -> Rc<Vec<Diagnostic>> {
        self.diagnostics
            .get_or_init(|| {
                let mut diagnostics = self.front.diagnostics.clone();
                if !has_errors(&diagnostics) {
                    let found = self.front.panic_diagnostics(&self.sources);
                    if !found.is_empty() {
                        diagnostics.extend(found);
                        sort_diagnostics(&mut diagnostics);
                    }
                    if !has_errors(&diagnostics) {
                        diagnostics
                            .extend(unused_variables_with_sources(&self.front, &self.sources));
                    }
                }
                Rc::new(diagnostics)
            })
            .clone()
    }
}

impl LspServer {
    pub(super) fn set_document(&mut self, uri: &str, text: &str) {
        if self.documents.get(uri).is_none_or(|old| old != text) {
            self.documents.insert(uri.to_string(), text.to_string());
            self.revisions.get_mut().overlay = None;
        }
    }

    pub(super) fn close_document(&mut self, uri: &str) {
        if self.documents.remove(uri).is_some() {
            self.revisions.get_mut().overlay = None;
        }
    }

    /// Recheck the URI mapping too. A previously absent file can now be a
    /// link and two open documents can alias one file. Keep document order.
    pub(super) fn open_files(&self) -> Rc<Sources> {
        let mut state = self.revisions.borrow_mut();
        let paths: Vec<_> = self
            .documents
            .keys()
            .filter_map(|uri| uri_to_path(uri))
            .map(|path| machine_paths::canonical_machine_path_buf(&path))
            .collect();
        if let Some((previous, open)) = &state.overlay {
            if *previous == paths {
                return open.clone();
            }
        }
        let texts = self
            .documents
            .iter()
            .filter_map(|(uri, text)| uri_to_path(uri).map(|_| text.clone()));
        let open = Rc::new(paths.iter().cloned().zip(texts).collect::<Sources>());
        state.overlay = Some((paths, open.clone()));
        open
    }

    fn revision(&self, path: &Path) -> anyhow::Result<Rc<Revision>> {
        let path = machine_paths::canonical_machine_path_buf(path);
        let sources = self.open_files();
        // Never walk a whole home or temporary directory to cache a loose
        // file. Unverifiable inputs still get the ordinary frontend.
        let mut state = self.revisions.borrow_mut();
        let fingerprint = find_manifest_root(&path)
            .filter(|_| state.small.as_ref() != Some(&path))
            .and_then(|_| crate::daemon::compute_input_fingerprint(&path, false).ok())
            .filter(|key| !key.is_empty());
        if let (Some(key), Some((previous, revision))) = (&fingerprint, &state.latest) {
            if key == previous && Rc::ptr_eq(&sources, &revision.sources) {
                return Ok(revision.clone());
            }
        }
        // A changed body, trait, effect, capability or drop can affect every
        // caller. Reuse only exact syntax and run all semantic passes again.
        state.latest = None;
        let front = LoadRequest::single(&sources)
            .reusing(&mut state.syntax)
            .frontend(&path, FrontendOptions::default())?;
        debug_assert!(front.known_costs.is_none());
        // For a small entry with at most one local import, rechecking the
        // code costs less than reading the full external library to prove a hit.
        let small = front.module_files.len() <= 2
            && !front
                .module_files
                .keys()
                .any(|name| name.starts_with("std."));
        state.small = small.then_some(path);
        let revision = Rc::new(Revision {
            front: Rc::new(front),
            sources,
            diagnostics: OnceCell::new(),
        });
        if let Some(key) = fingerprint.filter(|_| !small) {
            state.latest = Some((key, revision.clone()));
        }
        Ok(revision)
    }

    pub(super) fn program_of(&self, path: &Path) -> anyhow::Result<Rc<FrontendOutput>> {
        Ok(self.revision(path)?.front.clone())
    }

    pub(super) fn checked_diagnostics(&self, path: &Path) -> anyhow::Result<Rc<Vec<Diagnostic>>> {
        Ok(self.revision(path)?.diagnostics())
    }

    /// Give name lookup the project it would have opened. A file outside
    /// that program still gets the usual independent search.
    pub(super) fn names_for(&self, path: &Path, word: &str) -> (Names, Option<Rc<FrontendOutput>>) {
        let file = machine_paths::canonical_machine_path_buf(path);
        let entry = Names::project_entry(&file).unwrap_or_else(|| file.clone());
        let front = self.program_of(&entry).ok();
        let names = Names::from_revision(word, self.open_files(), front.clone());
        (names, front.filter(|_| file == entry))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::run_frontend_with_sources;

    const MAIN: &str = "module app.main;\nimport app.lib;\nimport app.helper;\nfn main() -> Int { helper.wrap(lib.value()) }\n";
    const LIB: &str = "module app.lib;\npub fn value() -> Int { 32 }\n";

    fn project() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(
            root.join("liyana.toml"),
            "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n",
        )
        .unwrap();
        let main = root.join("src/main.liy");
        let lib = root.join("src/lib.liy");
        fs::write(&main, MAIN).unwrap();
        fs::write(&lib, LIB).unwrap();
        fs::write(
            root.join("src/helper.liy"),
            "module app.helper;\npub fn wrap(n: Int) -> Int { n }\n",
        )
        .unwrap();
        (dir, main, lib)
    }

    fn fresh_and_warm(server: &LspServer, main: &Path) -> Rc<FrontendOutput> {
        let open = server.open_files();
        let mut fresh = run_frontend_with_sources(main, FrontendOptions::default(), &open).unwrap();
        let warm = server.program_of(main).unwrap();
        assert_eq!(
            serde_json::to_value(&warm.ast).unwrap(),
            serde_json::to_value(&fresh.ast).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&warm.ir).unwrap(),
            serde_json::to_value(&fresh.ir).unwrap()
        );
        assert!(warm.known_costs.is_none());
        fresh.check_panic_setting(&open);
        let warnings = unused_variables_with_sources(&fresh, &open);
        fresh.diagnostics.extend(warnings);
        // Deleting a module can make a program small. After restoring it,
        // the first request notices the new size without a fingerprint.
        // Only a request that recorded a fingerprint may be reused.
        let cached = server.revisions.borrow().latest.is_some();
        let checked = server.checked_diagnostics(main).unwrap();
        assert_eq!(
            serde_json::to_value(checked.as_ref()).unwrap(),
            serde_json::to_value(&fresh.diagnostics).unwrap()
        );
        if cached {
            assert!(Rc::ptr_eq(&warm, &server.program_of(main).unwrap()));
        }
        if !has_errors(&fresh.diagnostics) {
            assert!(Rc::ptr_eq(
                &checked,
                &server.checked_diagnostics(main).unwrap()
            ));
        }
        warm
    }

    #[test]
    fn a_lost_event_cannot_hide_a_changed_body_or_an_invalid_caller() {
        let (_dir, main, lib) = project();
        let server = LspServer::default();
        let original = fresh_and_warm(&server, &main);
        assert!(Rc::ptr_eq(&original, &server.program_of(&main).unwrap()));
        assert!(
            !has_errors(&original.diagnostics),
            "{:?}",
            original.diagnostics
        );
        let changes = [
            "pub fn value() -> Int { 33 }",
            "pub fn value(n: Int) -> Int { n }",
            "pub trait Show[T] { fn show(self: T) -> Int; }\npub fn value() -> Int { 32 }",
            "pub fn value() -> Int effects { io } { 32 }",
            "pub fn value() -> Int effects { io } capabilities { io } { 32 }",
            "trait Drop[T] { fn drop(self: T) -> (); }\nstruct Ticket { n: Int }\nimpl Drop[Ticket] { fn drop(self: Ticket) -> () { () } }\npub fn value() -> Int { 32 }",
            "pub fn value() -> Int { missing }",
            "\n\npub fn value() -> Int { missing }",
            "pub fn value() -> Int { 32 }",
        ];
        let mut previous = original;
        for (n, change) in changes.into_iter().enumerate() {
            fs::write(&lib, format!("module app.lib;\n{change}\n")).unwrap();
            let front = fresh_and_warm(&server, &main);
            assert!(!Rc::ptr_eq(&previous, &front));
            let expected = match n {
                1 => Some("E1213"),
                3 => Some("E2001"),
                4 => Some("E2009"),
                6 | 7 => Some("E1208"),
                _ => None,
            };
            if let Some(code) = expected {
                assert!(
                    front.diagnostics.iter().any(|d| d.code == code),
                    "{change} {code}"
                );
            } else {
                assert!(!has_errors(&front.diagnostics), "{:?}", front.diagnostics);
            }
            previous = front;
        }
        assert!(server.revisions.borrow().syntax.hits >= changes.len());
        fs::remove_file(&lib).unwrap();
        assert!(has_errors(&fresh_and_warm(&server, &main).diagnostics));
        fs::write(&lib, LIB).unwrap();
        assert!(!has_errors(&fresh_and_warm(&server, &main).diagnostics));
    }

    #[test]
    fn hover_tracks_the_current_body_even_when_only_its_modes_change() {
        let (_dir, main, _) = project();
        let original = "module app.main;\nimport std.map;\nfn count(m: Map[String, Int]) -> Int { map.size(m) }\nfn main() -> Int { 0 }\n";
        fs::write(&main, original).unwrap();
        let uri = path_to_uri(&main);
        let mut server = LspServer::default();
        let hover = |server: &LspServer| {
            let reply = server
                .hover_response(&json!({"params": {
                    "textDocument": {"uri": uri}, "position": {"line": 2, "character": 4}
                }}))
                .unwrap();
            reply["contents"]["value"].as_str().unwrap().to_owned()
        };
        assert!(hover(&server).contains("`m` borrows:"));
        server.set_document(
            &uri,
            &original.replace("map.size(m)", "map.close_map(m); 0"),
        );
        assert!(hover(&server).contains("`m` takes:"));
        server.set_document(&uri, &original.replace("map.size(m)", "missing"));
        assert!(!hover(&server).contains("**Parameters:**"));
        server.close_document(&uri);
        assert!(hover(&server).contains("`m` borrows:"));
    }

    #[test]
    fn overlays_follow_open_edit_undo_save_and_close_even_after_cancellation() {
        let (_dir, main, lib) = project();
        let mut server = LspServer::default();
        let notify = |server: &mut LspServer, method: &str, params: Value| {
            server
                .handle_message(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
                .unwrap()
        };
        let app = path_to_uri(&main);
        let module = path_to_uri(&lib);
        let unused = MAIN.replace("{ helper.wrap", "{\n    let unused = 1;\n    helper.wrap");
        notify(
            &mut server,
            "textDocument/didOpen",
            json!({"textDocument": {"uri": app, "text": unused}}),
        );
        let before = fresh_and_warm(&server, &main);
        let diagnostics = server.checked_diagnostics(&main).unwrap();
        assert!(
            diagnostics.iter().any(|d| d.code == "E6006"),
            "{diagnostics:?}"
        );
        let failed = LIB.replace("32", "oops");
        notify(
            &mut server,
            "textDocument/didOpen",
            json!({"textDocument": {"uri": module, "text": failed}}),
        );
        assert!(has_errors(&fresh_and_warm(&server, &main).diagnostics));
        notify(&mut server, "$/cancelRequest", json!({"id": 1}));
        notify(
            &mut server,
            "textDocument/didChange",
            json!({"textDocument": {"uri": module, "version": 2}, "contentChanges": [{"text": LIB}]}),
        );
        let undo = fresh_and_warm(&server, &main);
        assert!(!has_errors(&undo.diagnostics));
        assert!(!Rc::ptr_eq(&undo, &before));
        notify(
            &mut server,
            "textDocument/didSave",
            json!({"textDocument": {"uri": module}, "text": failed}),
        );
        assert!(has_errors(&fresh_and_warm(&server, &main).diagnostics));
        let cleared = notify(
            &mut server,
            "textDocument/didClose",
            json!({"textDocument": {"uri": module}}),
        );
        assert_eq!(cleared[0]["params"]["diagnostics"], json!([]));
        assert!(!has_errors(&fresh_and_warm(&server, &main).diagnostics));
        assert_eq!(server.open_files().len(), 1);
        assert_eq!(server.open_files().get(&main), Some(&unused));
    }
}
