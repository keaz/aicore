//! Objects of `clang` from earlier builds, for all projects of the user.
//!
//! The name of an entry is its key: a checksum of all that decides what `clang` writes (see
//! `codegen::objects`). An entry begins with a checksum of its name and its content, which
//! is compared at each use. A wrong entry counts as a missing one.
//!
//! Nothing here fails: a build without a cache is only slower.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::settings;
use crate::toolchain::build_cache_place;

/// `off`, or another folder for the cache.
pub const ENV_BUILD_CACHE: &str = "LIYANA_BUILD_CACHE";
/// The largest size of the cache in megabytes.
pub const ENV_BUILD_CACHE_MB: &str = "LIYANA_BUILD_CACHE_MB";

const DEFAULT_LIMIT_MB: u64 = 1024;
const MB: u64 = 1024 * 1024;
/// The folder in the place of the cache. Another form of the entries gets another name.
const OBJECTS: &str = "objects-1";
const SCRATCH: &str = ".tmp-";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Its time says when a build looked at the size of the cache.
const STAMP: &str = ".size";
/// To look at all entries takes time, so not each build does it.
const TIME_BETWEEN_LOOKS: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct BuildCache {
    folder: PathBuf,
    limit: u64,
    has_new: AtomicBool,
}

/// What the cache holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Contents {
    pub objects: usize,
    pub bytes: u64,
}

struct Entry {
    path: PathBuf,
    bytes: u64,
    last_use: SystemTime,
}

impl BuildCache {
    /// The cache of this user. There is none when it is switched off, or when there is no
    /// folder for it.
    pub fn of_user() -> Option<Self> {
        let place = match settings::var_os(ENV_BUILD_CACHE).filter(|value| !value.is_empty()) {
            Some(value) if is_off(&value) => return None,
            Some(folder) => std::path::absolute(folder).ok()?,
            None => build_cache_place()?,
        };
        let limit = settings::var(ENV_BUILD_CACHE_MB).ok();
        let limit = limit.and_then(|value| value.trim().parse().ok());
        let limit_mb: u64 = limit.unwrap_or(DEFAULT_LIMIT_MB);
        Some(Self::in_place(&place, limit_mb.saturating_mul(MB)))
    }

    fn in_place(place: &Path, limit: u64) -> Self {
        Self {
            folder: place.join(OBJECTS),
            limit,
            has_new: AtomicBool::new(false),
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// In bytes.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// The content of the entry `key`, when it is there and whole.
    pub(crate) fn get(&self, key: &str) -> Option<Vec<u8>> {
        if !is_private(&self.folder) {
            return None;
        }
        let path = self.folder.join(key);
        let mut file = File::open(&path).ok()?;
        let mut checksum = [0u8; 32];
        let mut content = Vec::new();
        let is_whole = file.read_exact(&mut checksum).is_ok()
            && file.read_to_end(&mut content).is_ok()
            && checksum == checksum_of(key, &content);
        if !is_whole {
            let _ = fs::remove_file(&path);
            return None;
        }
        // The oldest entries go first when the cache is full.
        if let Ok(file) = File::options().append(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(content)
    }

    pub(crate) fn put(&self, key: &str, content: &[u8]) {
        if content.len() as u64 <= self.limit && self.write(key, content).is_ok() {
            self.has_new.store(true, Ordering::Relaxed);
        }
    }

    /// Another process sees the whole entry or none.
    fn write(&self, key: &str, content: &[u8]) -> io::Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        self.make_folder()?;
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let scratch = format!("{SCRATCH}{}-{number}", std::process::id());
        let scratch = self.folder.join(scratch);
        let write = || {
            let mut file = File::create(&scratch)?;
            file.write_all(&checksum_of(key, content))?;
            file.write_all(content)?;
            drop(file);
            fs::rename(&scratch, self.folder.join(key))
        };
        let result = write();
        if result.is_err() {
            let _ = fs::remove_file(&scratch);
        }
        result
    }

    fn make_folder(&self) -> io::Result<()> {
        if let Some(parent) = self.folder.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&self.folder) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => Err(error),
            _ if is_private(&self.folder) => Ok(()),
            _ => Err(ErrorKind::PermissionDenied.into()),
        }
    }

    /// What a build does at its end. The cache can be larger than its limit for about a
    /// minute.
    pub(crate) fn finish(&self) {
        if !self.has_new.swap(false, Ordering::Relaxed) {
            return;
        }
        let stamp = self.folder.join(STAMP);
        let last_look = fs::metadata(&stamp).and_then(|about| about.modified());
        let is_recent =
            last_look.is_ok_and(|time| time.elapsed().is_ok_and(|age| age < TIME_BETWEEN_LOOKS));
        if !is_recent && fs::write(&stamp, "").is_ok() {
            self.trim();
        }
    }

    /// Removes the entries with the oldest use when the cache is too large.
    fn trim(&self) {
        let mut entries = self.entries();
        let mut bytes: u64 = entries.iter().map(|entry| entry.bytes).sum();
        if bytes <= self.limit {
            return;
        }
        // Some room, so that not each build has to remove something.
        let wanted = self.limit / 5 * 4;
        entries.sort_by_key(|entry| entry.last_use);
        for entry in entries {
            if bytes <= wanted {
                break;
            }
            if fs::remove_file(&entry.path).is_ok() {
                bytes -= entry.bytes;
            }
        }
    }

    /// The entries. Files that a stopped process left go away.
    fn entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        for file in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let Ok(about) = file.metadata() else { continue };
            let last_use = about.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(SCRATCH) && last_use.elapsed().is_ok_and(|age| age > DAY) {
                let _ = fs::remove_file(file.path());
            }
            if name.starts_with('.') {
                continue;
            }
            entries.push(Entry {
                path: file.path(),
                bytes: about.len(),
                last_use,
            });
        }
        entries
    }

    pub fn contents(&self) -> Contents {
        let entries = self.entries();
        Contents {
            objects: entries.len(),
            bytes: entries.iter().map(|entry| entry.bytes).sum(),
        }
    }

    /// Removes the cache. A build that runs at the same time makes it again.
    pub fn clear(&self) -> io::Result<Contents> {
        let contents = self.contents();
        match fs::remove_dir_all(&self.folder) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(contents),
        }
    }
}

fn is_off(value: &std::ffi::OsStr) -> bool {
    ["off", "0", "false", "no"].contains(&value.to_string_lossy().to_ascii_lowercase().as_str())
}

fn checksum_of(key: &str, content: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(key);
    hash.update(content);
    hash.finalize().into()
}

/// Whether only this user can use the folder. The folder of another user with the same
/// rights cannot be read at all.
#[cfg(unix)]
fn is_private(folder: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let about = fs::symlink_metadata(folder);
    about.is_ok_and(|about| about.is_dir() && about.permissions().mode() & 0o077 == 0)
}

#[cfg(not(unix))]
fn is_private(folder: &Path) -> bool {
    folder.is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123";

    fn cache(limit: u64) -> (tempfile::TempDir, BuildCache) {
        let place = tempfile::tempdir().expect("a folder");
        let cache = BuildCache::in_place(place.path(), limit);
        (place, cache)
    }

    #[test]
    fn an_entry_comes_back() {
        let (_place, cache) = cache(MB);
        assert_eq!(cache.get(KEY), None);
        cache.put(KEY, b"object");
        assert_eq!(cache.get(KEY).as_deref(), Some(b"object".as_slice()));
        cache.put(KEY, b"other");
        assert_eq!(cache.get(KEY).as_deref(), Some(b"other".as_slice()));
    }

    #[test]
    fn a_wrong_entry_counts_as_missing_and_goes_away() {
        let (_place, cache) = cache(MB);
        type Change = fn(&mut Vec<u8>);
        let changes: [(&str, Change); 5] = [
            ("another byte in the content", |bytes| bytes[33] ^= 1),
            ("another byte in the checksum", |bytes| bytes[3] ^= 1),
            ("a missing end", |bytes| bytes.truncate(34)),
            ("a short file", |bytes| bytes.truncate(5)),
            ("an empty file", Vec::clear),
        ];
        for (name, change) in changes {
            cache.put(KEY, b"object");
            let path = cache.folder().join(KEY);
            let mut bytes = fs::read(&path).expect("read the entry");
            change(&mut bytes);
            fs::write(&path, bytes).expect("change the entry");
            assert_eq!(cache.get(KEY), None, "{name}");
            assert!(!path.exists(), "{name}");
        }
    }

    #[test]
    fn the_name_of_an_entry_is_no_proof() {
        let (_place, cache) = cache(MB);
        cache.put(KEY, b"object");
        fs::rename(cache.folder().join(KEY), cache.folder().join("4567")).expect("rename");
        assert_eq!(cache.get("4567"), None);
    }

    #[test]
    fn the_entries_with_the_oldest_use_go_first() {
        let (_place, cache) = cache(1000);
        let hours_ago = |hours: u64| SystemTime::now() - Duration::from_secs(hours * 3600);
        for (key, age) in [("a", 5), ("b", 4), ("c", 3), ("d", 2)] {
            cache.put(key, &[0; 200]);
            let entry = File::options().append(true).open(cache.folder().join(key));
            let entry = entry.expect("open the entry");
            entry.set_modified(hours_ago(age)).expect("set the time");
        }
        cache.trim();
        assert_eq!(cache.contents().objects, 4, "the limit is not reached");

        assert!(cache.get("a").is_some());
        cache.put("e", &[0; 200]);
        cache.trim();
        let left = ["a", "b", "c", "d", "e"].map(|key| cache.get(key).is_some());
        assert_eq!(left, [true, false, false, true, true]);
    }

    #[test]
    fn a_build_looks_at_the_size_once_in_a_minute() {
        let (_place, cache) = cache(1000);
        let add = |keys: &[&str]| keys.iter().for_each(|key| cache.put(key, &[0; 500]));
        add(&["a", "b", "c"]);
        cache.finish();
        assert_eq!(cache.contents().objects, 1);
        add(&["d", "e"]);
        cache.finish();
        assert_eq!(cache.contents().objects, 3);

        let stamp = File::options()
            .append(true)
            .open(cache.folder().join(STAMP));
        let old = SystemTime::now() - 2 * TIME_BETWEEN_LOOKS;
        stamp
            .and_then(|stamp| stamp.set_modified(old))
            .expect("set the time");
        cache.finish();
        assert_eq!(cache.contents().objects, 3, "nothing is new");
        add(&["f"]);
        cache.finish();
        assert_eq!(cache.contents().objects, 1);
    }

    #[test]
    fn an_object_above_the_limit_is_not_kept() {
        let (_place, cache) = cache(3);
        cache.put(KEY, b"object");
        assert_eq!(cache.contents(), Contents::default());
    }

    #[test]
    fn clear_removes_all() {
        let (_place, cache) = cache(MB);
        cache.put(KEY, b"object");
        let removed = cache.clear().expect("clear");
        assert_eq!((removed.objects, removed.bytes), (1, 38));
        assert!(!cache.folder().exists());
        assert_eq!(cache.clear().expect("clear"), Contents::default());
    }

    #[cfg(unix)]
    #[test]
    fn only_a_private_folder_counts() {
        use std::os::unix::fs::PermissionsExt;
        let (place, cache) = cache(MB);
        cache.put(KEY, b"object");
        let mode_of = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode();
        assert_eq!(mode_of(cache.folder()) & 0o777, 0o700);

        let open = |mode| fs::set_permissions(cache.folder(), fs::Permissions::from_mode(mode));
        open(0o750).expect("open the folder for others");
        assert_eq!(cache.get(KEY), None);
        cache.put("4567", b"object");
        assert!(!cache.folder().join("4567").exists());

        // A folder that nobody can write to is no error.
        open(0o500).expect("take the right to write");
        cache.put("4567", b"object");
        assert!(cache.get(KEY).is_some());
        open(0o700).expect("give the right back");
        drop(place);
    }
}
