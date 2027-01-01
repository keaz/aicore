//! A pending directory exists exactly while recovery may be necessary. Before
//! the registry commit, its backups describe the old revision. After that
//! commit the durable request record proves which revision was published.
//! All entry points hold the project writer lock and then the registry lock.
use super::*;
use preview::{digest, file_digest, validate_path, Receipt};

const PENDING: &str = "pending-apply";
const RECORD: &str = "transaction.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileChange {
    path: String,
    before: Option<String>,
    after: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transaction {
    version: u32,
    project: String,
    request_id: String,
    revision: String,
    prior_registry: Option<String>,
    files: Vec<FileChange>,
    directories: BTreeSet<String>,
}

#[cfg(test)]
mod tests;

pub(super) fn pending(root: &Path) -> anyhow::Result<bool> {
    pending_in(&sessions_root(root))
}

pub(super) fn pending_in(folder: &Path) -> anyhow::Result<bool> {
    match fs::symlink_metadata(folder.join(PENDING)) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

pub(super) fn repair(root: &Path, reason: impl std::fmt::Display) -> Problem {
    let journal = sessions_root(root).join(PENDING);
    Problem::new(
        "recovery_required",
        format!(
            "publication needs recovery: {reason}. Stop writers, preserve {}, and run session recover. \
             If a file diverged, back it up and reconcile it with the recorded hashes before retrying",
            journal.display()
        ),
        "recover",
        json!({"journal": journal}),
    )
}

#[cfg(unix)]
fn sync_directory(dir: &Path) -> std::io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_dir: &Path) -> std::io::Result<()> {
    // std has no portable way to open a directory for fsync here.
    Ok(())
}

fn save(path: &Path, bytes: &[u8], permissions: Option<fs::Permissions>) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    let result = (|| {
        file.write_all(bytes)?;
        if let Some(mode) = permissions {
            file.set_permissions(mode)?;
        }
        file.sync_all()
    })();
    if result.is_err() {
        drop(file);
        let _ = fs::remove_file(path);
    }
    result
}

pub(super) fn replace_state(root: &Path, state: &SessionState) -> anyhow::Result<()> {
    let dir = sessions_root(root);
    let dest = state_path(root);
    let temp = dir.join(format!(".state-{}.tmp", std::process::id()));
    save(&temp, &serde_json::to_vec_pretty(state)?, None)
        .with_context(|| format!("failed to write {}", temp.display()))?;
    if let Err(err) = fs::rename(&temp, &dest) {
        let _ = fs::remove_file(&temp);
        return Err(err).with_context(|| format!("failed to replace {}", dest.display()));
    }
    sync_directory(&dir)?;
    Ok(())
}

fn unique_path(dir: &Path, kind: &str) -> PathBuf {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    dir.join(format!(".apply-{kind}-{}-{now}", std::process::id()))
}

/// Check every original input, any newly discovered project source, and
/// the clock immediately before the first rename and before recording success.
fn verify(
    root: &Path,
    receipt: &Receipt,
    now_ms: Option<u64>,
    published: bool,
) -> anyhow::Result<()> {
    for path in leases::project_inputs(root)? {
        let key = relativize_path(root, &path);
        if !receipt.inputs.contains_key(&key) {
            return Err(preview::moved(Some(&path)).into());
        }
    }
    for (name, hash) in &receipt.inputs {
        let file = root.join(name);
        let expected = if published {
            receipt.outputs.get(name).or(hash.as_ref())
        } else {
            hash.as_ref()
        };
        if file_digest(&file)?.as_ref() != expected {
            return Err(preview::moved(Some(&file)).into());
        }
    }
    let now = now_ms.unwrap_or_else(current_time_ms);
    if let Some(lease) = receipt.leases.iter().find(|l| l.expires_ms <= now) {
        return Err(Problem::new(
            "lock_expired",
            "a reviewed lease expired during publication",
            "reacquire",
            json!(lease),
        )
        .into());
    }
    Ok(())
}

impl Transaction {
    fn stage(
        root: &Path,
        dir: &Path,
        id: &str,
        receipt: &Receipt,
        project: &PatchedProject,
    ) -> anyhow::Result<Self> {
        let mut tx = Self {
            version: 1,
            project: display_path(root),
            request_id: id.to_owned(),
            revision: plan::fingerprint(receipt)?,
            prior_registry: file_digest(&state_path(root))?,
            files: Vec::new(),
            directories: BTreeSet::new(),
        };
        for (i, (path, old, new)) in project.changes().enumerate() {
            validate_path(root, path)?;
            let name = relativize_path(root, path);
            let before = old.map(|text| digest(text.as_bytes()));
            let after = digest(new.as_bytes());
            anyhow::ensure!(
                receipt.inputs.get(&name) == Some(&before)
                    && receipt.outputs.get(&name) == Some(&after),
                "unreviewed output {name}"
            );
            let mut permissions = None;
            if let Some(old) = old {
                let mode = fs::metadata(path)?.permissions();
                save(
                    &dir.join(format!("old-{i}")),
                    old.as_bytes(),
                    Some(mode.clone()),
                )?;
                permissions = Some(mode);
            }
            #[cfg(test)]
            tests::inject("stage", i)?;
            save(&dir.join(format!("new-{i}")), new.as_bytes(), permissions)?;
            for parent in path.ancestors().skip(1) {
                if parent.try_exists()? {
                    break;
                }
                tx.directories.insert(relativize_path(root, parent));
            }
            tx.files.push(FileChange {
                path: name,
                before,
                after,
            });
        }
        anyhow::ensure!(
            tx.files.len() == receipt.outputs.len(),
            "missing reviewed output"
        );
        save(&dir.join(RECORD), &serde_json::to_vec(&tx)?, None)?;
        sync_directory(dir)?;
        Ok(tx)
    }

    fn install(&self, root: &Path, dir: &Path) -> anyhow::Result<()> {
        for folder in &self.directories {
            let path = root.join(folder);
            fs::create_dir(&path)?;
            sync_directory(path.parent().context("missing parent")?)?;
        }
        for (i, file) in self.files.iter().enumerate() {
            let target = root.join(&file.path);
            validate_path(root, &target)?;
            let new = dir.join(format!("new-{i}"));
            if file_digest(&target)? != file.before
                || file_digest(&new)?.as_ref() != Some(&file.after)
            {
                return Err(preview::moved(Some(&target)).into());
            }
            #[cfg(test)]
            tests::inject("commit", i)?;
            if file.before.is_some() {
                fs::rename(&new, &target)?;
            } else {
                // Creation must never replace an unexpected file.
                fs::hard_link(&new, &target)?;
            }
            sync_directory(target.parent().context("missing parent")?)?;
            #[cfg(test)]
            tests::inject("installed", i)?;
        }
        Ok(())
    }
}

fn retire(dir: &Path) -> anyhow::Result<()> {
    // Never delete a live journal in pieces. A crash during cleanup leaves
    // only a retired, private directory that no reader can take for a commit.
    let folder = dir.parent().context("missing journal parent")?;
    let retired = unique_path(folder, "retired");
    fs::rename(dir, &retired)?;
    sync_directory(folder)?;
    if let Err(err) = fs::remove_dir_all(&retired) {
        eprintln!(
            "could not remove retired session backup {}: {err}",
            retired.display()
        );
    }
    Ok(())
}

/// Restoring is idempotent. It never guesses whether an unrelated third
/// version may be overwritten. Check the entire journal before the first edit.
fn recover_known(root: &Path, dir: &Path, tx: &Transaction) -> anyhow::Result<&'static str> {
    anyhow::ensure!(
        tx.version == 1 && tx.project == display_path(root),
        "unknown journal version or project"
    );
    let state = load_state(root)?;
    let committed = match state.completed.get(&tx.request_id) {
        Some(done) => {
            anyhow::ensure!(done.revision == tx.revision, "request identity differs");
            true
        }
        None => {
            anyhow::ensure!(
                file_digest(&state_path(root))? == tx.prior_registry,
                "registry changed"
            );
            false
        }
    };
    let mut eligible = BTreeSet::new();
    let mut restore = Vec::new();
    for (i, file) in tx.files.iter().enumerate() {
        let path = root.join(&file.path);
        validate_path(root, &path)?;
        for parent in path.ancestors().skip(1).take_while(|p| *p != root) {
            eligible.insert(relativize_path(root, parent));
        }
        let current = file_digest(&path)?;
        if !committed && current == file.before {
            continue;
        }
        anyhow::ensure!(
            current.as_ref() == Some(&file.after),
            "{} diverged from recorded data",
            file.path
        );
        if committed {
            continue;
        }
        if let Some(old) = &file.before {
            let backup = dir.join(format!("old-{i}"));
            anyhow::ensure!(
                fs::symlink_metadata(&backup)?.is_file()
                    && file_digest(&backup)?.as_ref() == Some(old),
                "damaged backup for {}",
                file.path
            );
        }
        restore.push((i, path, file));
    }
    anyhow::ensure!(
        tx.directories.is_subset(&eligible),
        "unexpected journal directory"
    );
    for (i, path, file) in restore.into_iter().rev() {
        #[cfg(test)]
        tests::inject("rollback", i)?;
        anyhow::ensure!(
            file_digest(&path)?.as_ref() == Some(&file.after),
            "{} changed during recovery",
            file.path
        );
        if file.before.is_some() {
            // Keep the backup until the whole transaction has been retired.
            let copy = unique_path(dir, "restore");
            fs::hard_link(dir.join(format!("old-{i}")), &copy)?;
            fs::rename(&copy, &path)?;
        } else {
            fs::remove_file(&path)?;
        }
        sync_directory(path.parent().context("missing parent")?)?;
    }
    if !committed {
        for folder in tx.directories.iter().rev() {
            // Never recursively remove a directory in the user's project.
            match fs::remove_dir(root.join(folder)) {
                Ok(()) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    for file in &tx.files {
        let expected = if committed {
            Some(&file.after)
        } else {
            file.before.as_ref()
        };
        anyhow::ensure!(
            file_digest(&root.join(&file.path))?.as_ref() == expected,
            "could not confirm {}",
            file.path
        );
    }
    retire(dir)?;
    Ok(if committed {
        "committed"
    } else {
        "rolled_back"
    })
}

pub(super) fn recover(root: &Path) -> anyhow::Result<&'static str> {
    if !pending(root)? {
        return Ok("clean");
    }
    let dir = sessions_root(root).join(PENDING);
    let result = (|| {
        anyhow::ensure!(
            fs::symlink_metadata(&dir)?.is_dir(),
            "invalid journal directory"
        );
        let tx: Transaction = serde_json::from_slice(&fs::read(dir.join(RECORD))?)?;
        recover_known(root, &dir, &tx)
    })();
    result.map_err(|err: anyhow::Error| repair(root, format!("{err:#}")).into())
}

pub(super) fn publish(
    root: &Path,
    id: &str,
    receipt: &Receipt,
    project: &PatchedProject,
    state: &SessionState,
    now_ms: Option<u64>,
) -> anyhow::Result<()> {
    let folder = sessions_root(root);
    let stage = unique_path(&folder, "preparing");
    let dir = folder.join(PENDING);
    let mut create = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        create.mode(0o700);
    }
    create.create(&stage)?;
    let prepared = (|| {
        let tx = Transaction::stage(root, &stage, id, receipt, project)?;
        verify(root, receipt, now_ms, false)?;
        fs::rename(&stage, &dir)?;
        Ok(tx)
    })();
    let tx = match prepared {
        Ok(tx) => tx,
        Err(error) => {
            let _ = fs::remove_dir_all(&stage);
            return Err(error);
        }
    };
    let installed = (|| {
        sync_directory(&folder)?;
        tx.install(root, &dir)?;
        verify(root, receipt, now_ms, true)?;
        anyhow::ensure!(
            file_digest(&state_path(root))? == tx.prior_registry,
            "registry changed during publication"
        );
        #[cfg(test)]
        tests::inject("registry", 0)?;
        write_state(root, state)?;
        #[cfg(test)]
        tests::inject("committed", 0)?;
        Ok(())
    })();
    match installed {
        Ok(()) => retire(&dir).map_err(|err| repair(root, err).into()),
        Err(error) => match recover(root)? {
            "committed" => Ok(()),
            _ => Err(error),
        },
    }
}
