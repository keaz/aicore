//! "Find all references": the places that name a declaration, in all files of the project.

use super::*;

impl LspServer {
    pub(super) fn references_response(&self, message: &Value) -> anyhow::Result<Value> {
        let (uri, line, character) = request_position(message)?;
        let text = self.document_text(&uri)?;
        let Some((start, word)) = word_with_start(&text, line, character) else {
            return Ok(Value::Null);
        };
        let Some(path) = uri_to_path(&uri) else {
            return Ok(Value::Null);
        };
        let context = message
            .get("params")
            .and_then(|params| params.get("context"));
        let with_declaration = context
            .and_then(|context| context.get("includeDeclaration"))
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let root = symbol_index_root(&path);
        let mut files = Vec::new();
        collect_project_sources(&root, &mut files)?;
        let open = self.open_files();
        // A new file that the editor has not saved yet.
        let folder = machine_paths::canonical_machine_path_buf(&root);
        let is_new = |file: &&PathBuf| {
            let is_source = file.extension().is_some_and(|it| it == "aic");
            is_source && file.starts_with(&folder) && !file.exists()
        };
        files.extend(open.keys().filter(is_new).cloned());

        let uses = Names::new(&word, open.clone()).uses(&path, start, &files);
        let mut texts = BTreeMap::new();
        let mut locations = Vec::new();
        for found in uses {
            if found.is_declaration && !with_declaration {
                continue;
            }
            let file = found.place.file;
            let text = texts
                .entry(file.clone())
                .or_insert_with(|| self.text_of(&file));
            locations.push(json!({
                "uri": path_to_uri(&as_written(&root, &file)),
                "range": offset_range_to_lsp_range(text, found.place.start, found.end)
            }));
        }
        Ok(Value::Array(locations))
    }
}
