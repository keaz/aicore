//! Packages from git repositories. All repositories are folders, so nothing needs the network.
#![cfg(unix)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use support::liyana;
use tempfile::TempDir;

/// A folder with repositories, projects and home folders.
struct Place(TempDir);

impl Place {
    fn new() -> Self {
        Self(tempfile::tempdir().expect("make a folder"))
    }

    fn path(&self, name: &str) -> PathBuf {
        let folder = fs::canonicalize(self.0.path()).expect("find the folder");
        folder.join(name)
    }

    fn write(&self, folder: &str, files: &[(&str, &str)]) -> PathBuf {
        let folder = self.path(folder);
        for (name, text) in files {
            let file = folder.join(name);
            fs::create_dir_all(file.parent().expect("a folder")).expect("make a folder");
            fs::write(file, text).expect("write a file");
        }
        folder
    }

    /// Adds a commit with `files` and the tag `tag` to the repository `name`. Returns its
    /// address and the commit.
    fn commit(&self, name: &str, files: &[(&str, &str)], tag: &str) -> (String, String) {
        let folder = self.write(name, files);
        if !folder.join(".git").exists() {
            git(&folder, &["init", "--quiet"]);
        }
        git(&folder, &["add", "--all"]);
        git(&folder, &["commit", "--quiet", "--message", tag]);
        git(
            &folder,
            &["tag", "--force", "--annotate", tag, "--message", tag],
        );
        let commit = git(&folder, &["rev-parse", "HEAD"]);
        (folder.display().to_string(), commit)
    }

    /// A package with the function `value`, which returns `value`.
    fn package(&self, name: &str, value: &str, dependencies: &str, tag: &str) -> (String, String) {
        let uses = dependencies
            .lines()
            .filter_map(|line| line.split_once(" ="));
        let imports: String = uses
            .map(|(name, _)| format!("import {name}.main;\n"))
            .collect();
        let source =
            format!("module {name}.main;\n{imports}pub fn value() -> Int {{\n    {value}\n}}\n");
        let manifest = format!("[package]\nname = \"{name}\"\n\n[dependencies]\n{dependencies}");
        let files = [("liyana.toml", &*manifest), ("src/main.liy", &*source)];
        self.commit(name, &files, tag)
    }

    /// A project whose program prints the value of `package`.
    fn project(&self, folder: &str, package: &str, dependencies: &str) -> PathBuf {
        let source = format!(
            "module app.main;\nimport std.io;\nimport {package}.main;\n\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    print_int({package}.main.value());\n    0\n}}\n"
        );
        let manifest = format!("[package]\nname = \"app\"\n\n[dependencies]\n{dependencies}");
        self.write(
            folder,
            &[("liyana.toml", &manifest), ("src/main.liy", &source)],
        )
    }

    fn command(&self, home: &str, folder: &Path, arguments: &[&str]) -> Command {
        let mut command = Command::new(liyana());
        command.args(arguments).current_dir(folder);
        command.env("HOME", self.path(home));
        command.env("LIYANA_HOME", self.path(home).join(".aic"));
        command.stdin(Stdio::null());
        without_settings(&mut command);
        command
    }

    fn aic(&self, home: &str, folder: &Path, arguments: &[&str]) -> Output {
        let mut command = self.command(home, folder, arguments);
        command.output().expect("run aic")
    }

    /// The output of a command that has to work.
    fn ok(&self, home: &str, folder: &Path, arguments: &[&str]) -> String {
        let output = self.aic(home, folder, arguments);
        assert!(output.status.success(), "{arguments:?}: {}", text(&output));
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// The text of a command that has to end with exactly one error, which is `code`.
    fn error(&self, home: &str, folder: &Path, arguments: &[&str], code: &str) -> String {
        let output = self.aic(home, folder, arguments);
        let text = text(&output);
        assert_eq!(output.status.code(), Some(1), "{arguments:?}: {text}");
        assert_eq!(text.matches("error[").count(), 1, "{arguments:?}: {text}");
        assert!(
            text.contains(&format!("error[{code}]")),
            "{arguments:?}: {text}"
        );
        text
    }

    /// The names in the cache of `home`.
    fn cached(&self, home: &str) -> Vec<String> {
        let entries = fs::read_dir(self.path(home).join(".aic/packages/git"));
        let entries = entries.into_iter().flatten().flatten();
        let mut names: Vec<_> = entries
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// A `git` that is the installed one, except that `cat-file` does `instead`.
    fn other_git(&self, instead: &str) -> String {
        let path = std::env::var("PATH").expect("PATH");
        let mut folders = std::env::split_paths(&path).map(|folder| folder.join("git"));
        let real = folders.find(|git| git.is_file()).expect("find git");
        let script = format!(
            "#!/bin/sh\ncase \" $* \" in\n*' cat-file '*) {instead} ;;\n*) exec '{}' \"$@\" ;;\nesac\n",
            real.display()
        );
        let folder = self.write("bin", &[("git", &script)]);
        fs::set_permissions(folder.join("git"), fs::Permissions::from_mode(0o755)).expect("chmod");
        format!("{}:{path}", folder.display())
    }
}

/// The settings of the user, and those of a hook that runs the tests, do not count.
fn without_settings(command: &mut Command) {
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
        command.env_remove(name);
    }
    command.env("GIT_CONFIG_GLOBAL", "/dev/null");
    command.env("GIT_CONFIG_NOSYSTEM", "1");
}

fn git(folder: &Path, arguments: &[&str]) -> String {
    let mut command = Command::new("git");
    command.args([
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.invalid",
    ]);
    command.args(["-c", "protocol.file.allow=always"]);
    command.args(arguments).current_dir(folder);
    without_settings(&mut command);
    let output = command.output().expect("run git");
    assert!(output.status.success(), "{arguments:?}: {}", text(&output));
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn text(output: &Output) -> String {
    let (out, err) = (&output.stdout, &output.stderr);
    format!(
        "{}{}",
        String::from_utf8_lossy(out),
        String::from_utf8_lossy(err)
    )
}

#[test]
fn a_project_builds_on_a_second_computer_and_offline() {
    let place = Place::new();
    let (json, json_commit) = place.package("json", "40", "", "v0.1.0");
    let uses_json = format!("json = {{ git = \"{json}\", rev = \"{json_commit}\" }}\n");
    let (http, http_commit) = place.package("http", "json.main.value() + 2", &uses_json, "v0.1.0");
    let dependency = "http = { git = \"../http\", tag = \"v0.1.0\" }\n";
    let first = place.project("first", "http", dependency);

    let text = place.error("one", &first, &["check", "."], "E2106");
    assert!(
        text.contains("`http`") && text.contains("run `liyana lock`"),
        "{text}"
    );
    place.ok("one", &first, &["lock"]);
    assert_eq!(place.ok("one", &first, &["run", "."]), "42\n");
    let lock = fs::read_to_string(first.join("liyana.lock")).expect("read liyana.lock");
    assert!(lock.contains("\"schema_version\": 3"), "{lock}");
    assert!(lock.contains("\"url\": \"../http\""), "{lock}");
    assert!(
        lock.contains(&http_commit) && lock.contains(&json_commit),
        "{lock}"
    );
    assert!(!lock.contains(".aic/packages"), "{lock}");

    // The second computer gets only the project.
    let second = place.project("second", "http", dependency);
    fs::copy(first.join("liyana.lock"), second.join("liyana.lock")).expect("copy liyana.lock");
    for command in ["check", "build", "run"] {
        // One error for each package that is missing.
        let output = place.aic("two", &second, &[command, ".", "--offline"]);
        let text = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert_eq!(text.matches("error[E2108]").count(), 2, "{text}");
        assert_eq!(text.matches("error[").count(), 2, "{text}");
        assert!(text.contains("the package `http`"), "{text}");
        assert!(text.contains("the package `json`"), "{text}");
    }
    assert!(place.cached("two").is_empty());
    assert_eq!(place.ok("two", &second, &["run", "."]), "42\n");

    // From now on nobody needs the repositories.
    for repository in [http, json] {
        fs::rename(&repository, format!("{repository}-away")).expect("move the repository");
    }
    assert_eq!(place.ok("two", &second, &["run", ".", "--offline"]), "42\n");
    place.ok("two", &second, &["check", "."]);
    place.ok("two", &second, &["lock", "--offline"]);
    let again = fs::read_to_string(second.join("liyana.lock")).expect("read liyana.lock");
    assert_eq!(again, lock);
    let text = place.error("two", &second, &["lock"], "E2134");
    assert!(
        text.contains("`http`") && text.contains("`../http`"),
        "{text}"
    );
    fs::remove_file(second.join("liyana.lock")).expect("remove liyana.lock");
    let text = place.error("two", &second, &["lock", "--offline"], "E2108");
    assert!(text.contains("`http`"), "{text}");
}

#[test]
fn a_tag_that_moved_is_an_error_with_both_commits() {
    let place = Place::new();
    let (_, old) = place.package("http", "1", "", "v0.1.0");
    let project = place.project(
        "app",
        "http",
        "http = { git = \"../http\", tag = \"v0.1.0\" }\n",
    );
    place.ok("one", &project, &["lock"]);
    let (_, new) = place.package("http", "2", "", "v0.1.0");

    for (home, arguments) in [("one", ["lock", "."]), ("two", ["check", "."])] {
        let text = place.error(home, &project, &arguments, "E2133");
        assert!(text.contains(&old) && text.contains(&new), "{text}");
    }
    assert!(place.cached("two").is_empty());
    // The files of the locked commit are still in the first cache.
    assert_eq!(place.ok("one", &project, &["run", "."]), "1\n");
    // What the help says.
    fs::remove_file(project.join("liyana.lock")).expect("remove liyana.lock");
    place.ok("one", &project, &["lock"]);
    assert_eq!(place.ok("one", &project, &["run", "."]), "2\n");
}

#[test]
fn two_versions_of_a_package_are_one_error_with_both_ways() {
    let place = Place::new();
    let (json, one) = place.package("json", "1", "", "v0.1.0");
    let uses_json = format!("json = {{ git = \"{json}\", tag = \"v0.1.0\" }}\n");
    let (http, _) = place.package("http", "json.main.value()", &uses_json, "v0.1.0");
    let (_, two) = place.package("json", "2", "", "v0.2.0");
    let http = format!("http = {{ git = \"{http}\", tag = \"v0.1.0\" }}\n");
    let own = |version: &str| format!("{http}json = {{ git = \"{json}\", {version} }}\n");
    let project = place.project("app", "http", &own("tag = \"v0.2.0\""));
    let ways = [
        format!("`app -> http -> json` has the tag `v0.1.0`, the commit `{one}`"),
        format!("`app -> json` has the tag `v0.2.0`, the commit `{two}`"),
    ];
    let text = place.error("one", &project, &["lock"], "E2132");
    assert!(ways.iter().all(|way| text.contains(way)), "{text}");

    // One commit under two names is one version.
    place.project("app", "http", &own(&format!("rev = \"{one}\"")));
    place.ok("one", &project, &["lock"]);
    assert_eq!(place.ok("one", &project, &["run", "."]), "1\n");

    // One commit from two addresses is one version too.
    let mirror = format!("{json}-mirror");
    let folder = place.path("");
    git(&folder, &["clone", "--quiet", "--mirror", &json, &mirror]);
    let line = format!("{http}json = {{ git = \"{mirror}\", tag = \"v0.1.0\" }}\n");
    place.project("app", "http", &line);
    place.ok("one", &project, &["lock"]);
    let lock = fs::read_to_string(project.join("liyana.lock")).expect("read liyana.lock");
    assert_eq!(lock.matches(&one).count(), 2, "{lock}");
    assert!(lock.contains(&format!("\"url\": \"{mirror}\"")), "{lock}");
    assert_eq!(place.ok("one", &project, &["run", "."]), "1\n");

    // The same for folders, without a lockfile and with an old one.
    let package = |version: &str, more: &str| {
        format!("[package]\nname = \"json\"\nversion = \"{version}\"\n{more}")
    };
    let json = |value: &str| format!("module json.main;\npub fn value() -> Int {{ {value} }}\n");
    let http = "[package]\nname = \"http\"\n[dependencies]\njson = { path = \"deps/json\" }\n";
    let main =
        "module http.main;\nimport json.main;\npub fn value() -> Int { json.main.value() }\n";
    let project = place.project("folders", "http", "http = { path = \"deps/http\" }\n");
    place.write(
        "folders/deps",
        &[
            ("http/liyana.toml", http),
            ("http/src/main.liy", main),
            ("http/deps/json/liyana.toml", &package("0.1.0", "")),
            ("http/deps/json/src/main.liy", &json("1")),
            ("json/liyana.toml", &package("0.2.0", "")),
            ("json/src/main.liy", &json("2")),
        ],
    );
    place.ok("one", &project, &["lock"]);
    let dependencies = "http = { path = \"deps/http\" }\njson = { path = \"deps/json\" }\n";
    place.project("folders", "http", dependencies);
    let ways = [
        "`app -> http -> json` has version 0.1.0, the folder `deps/http/deps/json`",
        "`app -> json` has version 0.2.0, the folder `deps/json`",
    ];
    for command in ["lock", "check"] {
        let text = place.error("one", &project, &[command, "."], "E2132");
        assert!(ways.iter().all(|way| text.contains(way)), "{text}");
    }
    fs::remove_file(project.join("liyana.lock")).expect("remove liyana.lock");
    place.error("one", &project, &["check", "."], "E2132");
}

#[test]
fn an_address_starts_no_command() {
    let place = Place::new();
    let mark = place.path("mark");
    let touch = format!("touch {}", mark.display());
    let addresses = [
        format!("ext::sh -c {}", touch.replace(' ', "% ")),
        format!("--upload-pack={touch}"),
        "-u".to_string(),
        format!("ssh://-oProxyCommand={}/x", touch.replace(' ', "%20")),
        "http://example.invalid/http".to_string(),
        "https://name:secret@example.invalid/http".to_string(),
    ];
    for address in &addresses {
        let line = format!("http = {{ git = \"{address}\", tag = \"v0.1.0\" }}\n");
        let project = place.project("app", "http", &line);
        for command in ["lock", "check"] {
            place.error("one", &project, &[command, "."], "E2128");
        }
    }
    // A tag cannot do it either, and neither can a package or a changed `liyana.lock`.
    place.package("http", "1", "", "v0.1.0");
    let project = place.project(
        "app",
        "http",
        "http = { git = \"../http\", tag = \"--x\" }\n",
    );
    place.error("one", &project, &["lock"], "E2128");
    let line = format!("json = {{ git = \"{}\", tag = \"v1\" }}\n", addresses[0]);
    place.package("evil", "1", &line, "v0.1.0");
    let project = place.project(
        "app",
        "evil",
        "evil = { git = \"../evil\", tag = \"v0.1.0\" }\n",
    );
    place.error("one", &project, &["lock"], "E2128");
    let project = place.project(
        "app",
        "http",
        "http = { git = \"../http\", tag = \"v0.1.0\" }\n",
    );
    place.ok("one", &project, &["lock"]);
    let lock = fs::read_to_string(project.join("liyana.lock")).expect("read liyana.lock");
    let changed = lock.replace("../http", &addresses[0]);
    fs::write(project.join("liyana.lock"), changed).expect("write liyana.lock");
    place.error("two", &project, &["check", "."], "E2106");
    assert!(!mark.exists());
}

#[test]
fn a_fetch_that_stops_leaves_no_entry() {
    let place = Place::new();
    let (_, commit) = place.package("http", "7", "", "v0.1.0");
    let project = place.project(
        "app",
        "http",
        "http = { git = \"../http\", tag = \"v0.1.0\" }\n",
    );

    // `git` ends in the middle of the first file.
    let half = "echo \"$(echo x) blob 1000\"; printf half; exit 1";
    let mut command = place.command("one", &project, &["lock"]);
    let output = command.env("PATH", place.other_git(half)).output();
    let text = text(&output.expect("run aic"));
    assert!(text.contains("error[E2134]"), "{text}");
    assert!(place.cached("one").is_empty(), "{:?}", place.cached("one"));

    // `liyana` ends in the middle of the first file.
    let mut command = place.command("one", &project, &["lock"]);
    command.env("PATH", place.other_git("exec sleep 60"));
    let mut child = command.stderr(Stdio::null()).spawn().expect("start aic");
    let end = Instant::now() + Duration::from_secs(120);
    let has_file = || {
        let folder = place.path("one").join(".aic/packages/git");
        let scratch = place.cached("one").into_iter().next();
        scratch.is_some_and(|scratch| folder.join(scratch).join("new/files/liyana.toml").exists())
    };
    while !has_file() {
        assert!(Instant::now() < end, "no fetch");
        std::thread::sleep(Duration::from_millis(5));
    }
    child.kill().expect("stop aic");
    child.wait().expect("wait for aic");
    assert!(!place.cached("one").contains(&commit));

    place.ok("one", &project, &["lock"]);
    assert_eq!(place.ok("one", &project, &["run", ".", "--offline"]), "7\n");
}

#[test]
fn commands_at_the_same_time_share_the_cache() {
    let place = Place::new();
    let (_, commit) = place.package("http", "7", "", "v0.1.0");
    let project = place.project(
        "app",
        "http",
        "http = { git = \"../http\", tag = \"v0.1.0\" }\n",
    );
    place.ok("one", &project, &["lock"]);
    let start = |_| {
        let mut command = place.command("two", &project, &["check", "."]);
        let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command.spawn().expect("start aic")
    };
    let children: Vec<_> = (0..4).map(start).collect();
    for child in children {
        let output = child.wait_with_output().expect("wait for aic");
        assert!(output.status.success(), "{}", text(&output));
    }
    assert_eq!(place.cached("two"), [commit]);
}

#[test]
fn a_changed_file_in_the_cache_is_fetched_again() {
    let place = Place::new();
    let (_, commit) = place.package("http", "7", "", "v0.1.0");
    let project = place.project(
        "app",
        "http",
        "http = { git = \"../http\", tag = \"v0.1.0\" }\n",
    );
    place.ok("one", &project, &["lock"]);
    let folder = place.path("one").join(".aic/packages/git").join(&commit);
    let file = folder.join("files/src/main.liy");
    let source = fs::read_to_string(&file).expect("read the source");
    let permissions = fs::metadata(&file).expect("find the source").permissions();
    assert!(permissions.readonly());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).expect("chmod");
    fs::write(&file, source.replace('7', "8")).expect("change the source");
    let text = place.error("one", &project, &["check", ".", "--offline"], "E2109");
    assert!(text.contains("`http`"), "{text}");
    assert_eq!(place.ok("one", &project, &["run", "."]), "7\n");
    assert_eq!(fs::read_to_string(&file).expect("read the source"), source);
}

#[test]
fn a_repository_without_a_usable_package_is_an_error() {
    let place = Place::new();
    let (http, _) = place.package("http", "7", "", "v0.1.0");
    let project = place.project(
        "app",
        "http",
        "http = { git = \"../http\", tag = \"v0.1\" }\n",
    );
    let text = place.error("one", &project, &["lock"], "E2134");
    assert!(
        text.contains("no tag `v0.1`") && text.contains("`v0.1.0`"),
        "{text}"
    );

    // Links do not count, because they can lead out of the package.
    std::os::unix::fs::symlink("/etc/hosts", Path::new(&http).join("hosts")).expect("link");
    let (_, commit) = place.commit("http", &[], "v0.2.0");
    let project = place.project(
        "app",
        "http",
        "http = { git = \"../http\", tag = \"v0.2.0\" }\n",
    );
    place.ok("one", &project, &["lock"]);
    let files = place
        .path("one")
        .join(".aic/packages/git")
        .join(commit)
        .join("files");
    assert!(files.join("liyana.toml").is_file());
    assert!(fs::symlink_metadata(files.join("hosts")).is_err());

    git(
        Path::new(&http),
        &["submodule", "--quiet", "add", &http, "part"],
    );
    place.commit("http", &[], "v0.3.0");
    let project = place.project(
        "app",
        "http",
        "http = { git = \"../http\", tag = \"v0.3.0\" }\n",
    );
    let text = place.error("one", &project, &["lock"], "E2134");
    assert!(text.contains("the submodule `part`"), "{text}");

    place.commit("empty", &[("README.md", "no package\n")], "v0.1.0");
    let project = place.project(
        "app",
        "empty",
        "empty = { git = \"../empty\", tag = \"v0.1.0\" }\n",
    );
    let text = place.error("one", &project, &["lock"], "E2134");
    assert!(text.contains("no `liyana.toml`"), "{text}");
}

#[test]
fn a_package_with_the_new_ending_works() {
    let place = Place::new();
    let value = "module http.parts.value;\npub fn value() -> Int {\n    7\n}\n";
    let main = "module http.main;\nimport http.parts.value;\npub fn value() -> Int {\n    value.value()\n}\n";
    let manifest = "[package]\nname = \"http\"\n";
    let files = [
        ("aic.toml", manifest),
        ("src/main.liy", main),
        ("src/http/parts/value.liy", value),
    ];
    let (http, _) = place.commit("http", &files, "v0.1.0");
    let dependency = "http = { git = \"../http\", tag = \"v0.1.0\" }\n";
    let project = place.project("app", "http", dependency);
    place.ok("one", &project, &["lock"]);
    for arguments in [
        &["check", "."][..],
        &["check", ".", "--offline"],
        &["build", "."],
    ] {
        place.ok("one", &project, arguments);
    }
    assert_eq!(place.ok("one", &project, &["run", "."]), "7\n");

    // A source that is a link can lead out of the package.
    std::os::unix::fs::symlink("/etc/hosts", Path::new(&http).join("src/more.liy")).expect("link");
    place.commit("http", &[], "v0.2.0");
    let project = place.project("app", "http", &dependency.replace("0.1", "0.2"));
    let text = place.error("one", &project, &["lock"], "E2134");
    assert!(text.contains("`src/more.liy` is a symbolic link"), "{text}");
}

#[test]
fn a_workspace_and_a_folder_in_a_repository_work() {
    let place = Place::new();
    let http = "[package]\nname = \"http\"\n[dependencies]\njson = { path = \"deps/json\" }\n";
    let main =
        "module http.main;\nimport json.main;\npub fn value() -> Int { json.main.value() }\n";
    place.commit(
        "http",
        &[
            ("liyana.toml", http),
            ("src/main.liy", main),
            ("deps/json/liyana.toml", "[package]\nname = \"json\"\n"),
            (
                "deps/json/src/main.liy",
                "module json.main;\npub fn value() -> Int { 5 }\n",
            ),
        ],
        "v0.1.0",
    );
    let members = "[workspace]\nmembers = [\"app\", \"tool\"]\n";
    let tool = "[package]\nname = \"tool\"\n";
    let root = place.write(
        "all",
        &[
            ("liyana.workspace.toml", members),
            ("tool/liyana.toml", tool),
            (
                "tool/src/main.liy",
                "module tool.main;\nfn main() -> Int { 0 }\n",
            ),
        ],
    );
    let line = "http = { git = \"../../http\", tag = \"v0.1.0\" }\n";
    let app = place.project("all/app", "http", line);
    place.ok("one", &root, &["lock"]);
    let lock = fs::read_to_string(root.join("liyana.lock")).expect("read liyana.lock");
    assert!(lock.contains("\"url\": \"../http\""), "{lock}");
    assert!(lock.contains("\"dir\": \"deps/json\""), "{lock}");
    place.ok("one", &root, &["check", "."]);
    for arguments in [&["run", "."][..], &["run", ".", "--offline"]] {
        assert_eq!(place.ok("one", &app, arguments), "5\n");
    }

    // A new commit in `liyana.lock` builds the member that uses the package, and no other one.
    let build = || {
        let shown = place.ok("one", &root, &["build", "."]);
        (
            shown.matches("built ").count(),
            shown.matches("up-to-date ").count(),
        )
    };
    assert_eq!(build(), (2, 0));
    assert_eq!(build(), (0, 2));
    let source = "module json.main;\npub fn value() -> Int { 6 }\n";
    place.commit("http", &[("deps/json/src/main.liy", source)], "v0.1.0");
    fs::remove_file(root.join("liyana.lock")).expect("remove liyana.lock");
    place.ok("one", &root, &["lock"]);
    assert_eq!(build(), (1, 1));
    assert_eq!(place.ok("one", &app, &["run", "."]), "6\n");

    // A package cannot name a folder outside of its repository.
    let out = http.replace("deps/json", "../json");
    place.commit("http", &[("liyana.toml", &out)], "v0.2.0");
    place.project("all/app", "http", &line.replace("0.1.0", "0.2.0"));
    let text = place.error("one", &root, &["lock"], "E2134");
    assert!(
        text.contains("`../json`") && text.contains("`app -> http -> json`"),
        "{text}"
    );
}

/// Runs the job for the packages of `list`.
fn run_job(list: &Path) -> Output {
    let mut command = Command::new("python3");
    command
        .args(["scripts/ci/packages.py", "--aic", liyana(), "--list"])
        .arg(list)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env_remove("LIYANA_TEST_NO_REAL_IO")
        .env_remove("AIC_TEST_NO_REAL_IO");
    without_settings(&mut command);
    command.output().expect("run the job")
}

#[test]
fn the_job_for_the_packages_names_a_broken_one() {
    let place = Place::new();
    let (json, _) = place.package("json", "1", "", "v0.1.0");
    let uses_json = format!("json = {{ git = \"{json}\", tag = \"v0.1.0\" }}\n");
    let (http, _) = place.package("http", "json.main.value()", &uses_json, "v0.9.0");
    // Only the newest version counts, and it is broken in an example.
    let example = "module example.main;\nfn main() -> Int { \"text\" }\n";
    place.commit("http", &[("examples/broken.liy", example)], "v0.10.0");
    let list = format!("# name address\nhttp {http}\n\njson {json}\n");
    let list = place.write(
        "list",
        &[("packages.txt", &list), ("empty.txt", "# none\n")],
    );
    let run = |name: &str| run_job(&list.join(name));
    let output = run("packages.txt");
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(
        shown.contains("BROKEN  http v0.10.0: liyana check examples/broken.liy"),
        "{shown}"
    );
    assert!(shown.contains("ok      json v0.1.0"), "{shown}");
    assert!(
        shown.ends_with("packages: 1 of 2 are broken: http\n"),
        "{shown}"
    );
    let output = run("empty.txt");
    assert!(output.status.success() && text(&output).contains("nothing was built"));
}

#[test]
fn the_package_job_checks_both_sides_of_a_pinned_migration() {
    let place = Place::new();
    let old = "module reader;
import std.json;
pub fn is_invalid(err: JsonError) -> Bool {
    match err { InvalidInput => true, _ => false }
}
";
    let fixed = old.replace("InvalidInput =>", "InvalidInput(_) =>");
    let (url, tag) = place.commit(
        "reader",
        &[
            ("aic.toml", "[package]\nname = \"reader\"\n"),
            ("src/reader.aic", old),
        ],
        "v0.1.0",
    );
    let repo = place.path("reader");
    git(&repo, &["mv", "src/reader.aic", "src/reader.liy"]);
    let (_, good) = place.commit("reader", &[("src/reader.liy", &fixed)], "fixed");
    let (_, other) = place.commit(
        "reader",
        &[("src/reader.liy", &format!("{fixed}\n"))],
        "other",
    );
    let (_, bad) = place.commit(
        "reader",
        &[
            ("src/reader.liy", &fixed),
            ("examples/bad.liy", "fn main() -> Int { true }\n"),
        ],
        "broken",
    );
    let run = |from: &str, code: &str, to: &str, success: bool, expected: &str| {
        let line = format!("reader {url} migrate=v0.1.0:{from}:{code}:{to}\n");
        let folder = place.write("list", &[("packages.txt", &line)]);
        let output = run_job(&folder.join("packages.txt"));
        let shown = text(&output);
        assert_eq!(output.status.success(), success, "{shown}");
        assert!(shown.contains(expected), "{shown}");
    };
    run(&tag, "E1242", &good, true, "after migration");
    run(&good, "E1242", &good, false, "tag moved");
    run(&tag, "E1208", &good, false, "expected only E1208");
    run(&tag, "E1242", &other, false, "different sources");
    run(&tag, "E1242", &bad, false, "liyana check examples/bad.liy");
    run(&tag, "E1242", "main", false, "is not");

    // Even if the upstream commit is good, the example in the migrated release must pass.
    let (_, with_bad_example) = place.commit("reader", &[("src/reader.liy", old)], "v0.1.0");
    run(
        &with_bad_example,
        "E1242",
        &good,
        false,
        "liyana check examples/bad.liy",
    );

    // A newer release must pass on its own, even with the same error as the old one.
    place.commit(
        "reader",
        &[("examples/bad.liy", "fn main() -> Int { 0 }\n")],
        "v0.2.0",
    );
    run(
        &tag,
        "E1242",
        &good,
        false,
        "BROKEN  reader v0.2.0: liyana check .",
    );
}

/// `liyana test` refuses sockets, so the line of a package whose tests need them says so.
#[test]
fn the_job_for_the_packages_uses_the_settings_of_a_package() {
    let place = Place::new();
    let test = "module socket_test;

import std.net;
import std.testing;

#[test]
fn a_socket_opens() -> () effects { net, panic } capabilities { net } {
    assert(tcp_listen(\"127.0.0.1:0\").is_ok());
}
";
    place.package("server", "1", "", "v0.0.1");
    let (server, _) = place.commit("server", &[("tests/socket_test.liy", test)], "v0.1.0");
    let list = place.write(
        "list",
        &[
            (
                "packages.txt",
                &format!("server {server} LIYANA_TEST_NO_REAL_IO=0\nother {server}\n"),
            ),
            ("wrong.txt", &format!("server {server} PATH=/tmp\n")),
        ],
    );
    let shown = text(&run_job(&list.join("packages.txt")));
    assert!(shown.contains("ok      server v0.1.0"), "{shown}");
    assert!(
        shown.contains("BROKEN  other v0.1.0: liyana test: exit code 1"),
        "{shown}"
    );
    let output = run_job(&list.join("wrong.txt"));
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output).contains("is not `name address LIYANA_NAME=value ..`"),
        "{}",
        text(&output)
    );
}
