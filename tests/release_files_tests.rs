//! The files of a release, and the check that a user does with them (#561).
//!
//! The signature of the attestation needs GitHub, so only a release proves it.
//! Here a small program takes the place of `gh`. It knows the checksums of the
//! files that the release built, and it writes down how it was called.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::{tempdir, TempDir};

mod support;

const PAGE: &str = "docs/release/verify-download.md";
const CHECK: &str = "scripts/release/check_download.sh";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &str) -> String {
    fs::read_to_string(repo_root().join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn target() -> String {
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    format!("{}-{arch}", std::env::consts::OS)
}

fn version() -> String {
    format!("v{}", env!("CARGO_PKG_VERSION"))
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn write_program(path: &Path, content: &str) {
    fs::write(path, content).expect("write program");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("make it a program");
}

/// Scripts in the place of `liyana` and `aic`. Returns the path of `liyana`.
fn write_programs(dir: &Path, liyana: &str, aic: &str) -> PathBuf {
    write_program(&dir.join("aic"), aic);
    let program = dir.join("liyana");
    write_program(&program, liyana);
    program
}

fn release_files(args: &[&str]) -> Output {
    Command::new("python3")
        .arg("scripts/release/release_files.py")
        .args(args)
        .current_dir(repo_root())
        .output()
        .expect("run release_files.py")
}

struct Release {
    dir: TempDir,
    archive: PathBuf,
}

impl Release {
    fn folder(&self) -> PathBuf {
        self.dir.path().join("release")
    }

    /// A release with `program`, and with a `gh` that accepts only its files.
    fn new(program: &Path) -> Release {
        let dir = tempdir().expect("tempdir");
        let folder = dir.path().join("release");
        let folder_text = folder.to_str().expect("path");
        let packed = release_files(&[
            "pack",
            "--program",
            program.to_str().expect("path"),
            "--version",
            &version(),
            "--target",
            &target(),
            "--output",
            folder_text,
        ]);
        assert!(packed.status.success(), "{}", text(&packed));
        let archive = PathBuf::from(String::from_utf8_lossy(&packed.stdout).trim());
        let release = Release { dir, archive };
        release.write_sums();
        fs::copy(folder.join("SHA256SUMS"), folder.join("attestations.jsonl"))
            .expect("write attestations");

        let bin = release.dir.path().join("bin");
        fs::create_dir(&bin).expect("create bin");
        write_program(
            &bin.join("gh"),
            &format!(
                "#!/bin/sh\necho \"$@\" >> '{}'\nsum=$(python3 -c 'import hashlib, sys; \
                 print(hashlib.sha256(open(sys.argv[1], \"rb\").read()).hexdigest())' \"$3\")\n\
                 grep -q \"^$sum \" attestations.jsonl || {{ echo 'no attestation' >&2; exit 1; }}\n",
                release.calls().display()
            ),
        );
        release
    }

    /// The same with scripts in the place of the programs.
    fn with_script() -> Release {
        let dir = tempdir().expect("tempdir");
        let script = "#!/bin/sh\necho \"started\"\nexit 9\n";
        let program = write_programs(dir.path(), script, script);
        Release::new(&program)
    }

    fn calls(&self) -> PathBuf {
        self.dir.path().join("gh-calls")
    }

    fn write_sums(&self) {
        let sums = release_files(&["sums", self.folder().to_str().expect("path")]);
        assert!(sums.status.success(), "{}", text(&sums));
    }

    fn change_archive(&self) {
        let mut bytes = fs::read(&self.archive).expect("read archive");
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        fs::write(&self.archive, bytes).expect("change archive");
    }

    fn check(&self) -> Output {
        self.check_version(&version())
    }

    fn check_version(&self, version: &str) -> Output {
        let path = format!(
            "{}:{}",
            self.dir.path().join("bin").display(),
            std::env::var("PATH").expect("PATH")
        );
        Command::new(repo_root().join(CHECK))
            .arg(self.folder())
            .args([version, &target()])
            .current_dir(self.dir.path())
            .env("PATH", path)
            .output()
            .expect("run check_download.sh")
    }

    fn check_fails(&self, step: &str, reason: &str) {
        let output = self.check();
        let text = text(&output);
        assert!(!output.status.success(), "{text}");
        assert!(text.contains(step), "{text}");
        assert!(text.contains(reason), "{text}");
        assert!(!text.contains("== install"), "it was installed:\n{text}");
    }
}

/// On macOS the script gives the archive the mark of a browser first. The home
/// folder is empty, so this is a computer that never had `liyana`.
#[test]
fn a_user_can_check_install_and_use_a_download() {
    let release = Release::new(Path::new(support::compiler_for_archive()));
    let output = release.check();
    let text = text(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("installed Liyana standard library"), "{text}");
    assert!(text.contains("check: ok"), "{text}");
    assert!(text.contains("served 2"), "{text}");

    let calls = fs::read_to_string(release.calls()).expect("gh was called");
    for part in [
        "--repo keaz/aicore ",
        "--signer-workflow keaz/aicore/.github/workflows/release.yml ",
        &format!("--source-ref refs/tags/{} ", version()),
        "--deny-self-hosted-runners",
    ] {
        assert!(calls.contains(part), "missing `{part}` in {calls}");
    }
}

#[test]
fn a_changed_download_fails_the_checksum() {
    let release = Release::with_script();
    release.change_archive();
    release.check_fails("== checksum", "FAILED");
}

/// Somebody who can change the archive can change the list of checksums too.
#[test]
fn a_changed_download_with_a_new_checksum_fails_the_attestation() {
    let release = Release::with_script();
    release.change_archive();
    release.write_sums();
    release.check_fails("== attestation", "no attestation");
}

#[test]
fn a_download_that_is_not_in_the_list_of_checksums_fails() {
    let release = Release::with_script();
    let sums = release.folder().join("SHA256SUMS");
    fs::write(&sums, format!("{}  other.tar.gz\n", "0".repeat(64))).expect("write sums");
    release.check_fails("== checksum", "no file was verified");
}

/// Puts the files of the archive into an archive with another name, with new checksums
/// and an attestation. `keep` has the files that stay.
fn archive_with_names(release: &Release, folder: &str, archive: &str, keep: &[&str]) {
    let work = tempdir().expect("tempdir");
    let tar = |arguments: &[&str]| {
        let output = Command::new("tar")
            .args(arguments)
            .current_dir(work.path())
            .output()
            .expect("run tar");
        assert!(output.status.success(), "{}", text(&output));
    };
    let of_release = release.archive.to_str().expect("path");
    tar(&["-xzf", of_release]);
    let unpacked = work
        .path()
        .join(format!("liyana-{}-{}", version(), target()));
    for entry in fs::read_dir(&unpacked).expect("read the files") {
        let entry = entry.expect("entry");
        let name = entry.file_name();
        if !keep.iter().any(|it| name.to_str() == Some(it)) {
            fs::remove_file(entry.path()).expect("remove");
        }
    }
    let moved = work.path().join(folder);
    if moved != unpacked {
        fs::rename(&unpacked, &moved).expect("rename");
    }
    fs::remove_file(&release.archive).expect("remove the archive");
    let new = release.folder().join(format!("{archive}.tar.gz"));
    tar(&["-czf", new.to_str().expect("path"), folder]);
    release.write_sums();
    let sums = release.folder().join("SHA256SUMS");
    fs::copy(sums, release.folder().join("attestations.jsonl")).expect("write attestations");
}

const LICENSES: [&str; 5] = [
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "COPYRIGHT.md",
    "THIRD-PARTY-LICENSES.txt",
    "RUST-LIBRARY-LICENSES.html",
];

/// The releases before 0.3.0 are from before the language got its name. Their archives have
/// another name and only the program `aic`. The signature is from the same workflow.
#[test]
fn a_release_from_before_the_new_name_keeps_its_names_and_its_signer() {
    let dir = tempdir().expect("tempdir");
    let old = r#"#!/bin/sh
echo "aic $*" >> "COMMANDS"
case "$1" in
  --version) echo "aic 0.1.0" ;;
  build)
    for output; do :; done
    printf '#!/bin/sh\necho "/hello: HTTP/1.1 200 OK: hello from Liyana"\necho "served 2"\n' > "$output"
    chmod +x "$output" ;;
esac
"#;
    let commands = dir.path().join("commands");
    let old = old.replace("COMMANDS", commands.to_str().expect("path"));
    let program = write_programs(dir.path(), "#!/bin/sh\nexit 9\n", &old);
    let release = Release::new(&program);
    let name = format!("aicore-v0.1.0-{}", target());
    archive_with_names(&release, &name, &name, &[&LICENSES[..], &["aic"]].concat());

    let output = release.check_version("v0.1.0");
    assert!(output.status.success(), "{}", text(&output));
    let called = fs::read_to_string(commands).expect("aic was called");
    for command in [
        "aic setup",
        "aic init hello",
        "aic run hello",
        "http_exchange.aic",
    ] {
        assert!(called.contains(command), "missing `{command}` in {called}");
    }
    let signature = fs::read_to_string(release.calls()).expect("gh was called");
    for part in [
        &format!("verify {name}.tar.gz "),
        "--signer-workflow keaz/aicore/.github/workflows/release.yml ",
        "--source-ref refs/tags/v0.1.0 ",
    ] {
        assert!(signature.contains(part), "missing `{part}` in {signature}");
    }

    // A later release does not have the former name.
    let later = format!("aicore-v0.9.0-{}", target());
    fs::rename(
        release.folder().join(format!("{name}.tar.gz")),
        release.folder().join(format!("{later}.tar.gz")),
    )
    .expect("rename");
    let output = text(&release.check_version("v0.9.0"));
    let reason = format!("there is no liyana-v0.9.0-{}.tar.gz", target());
    assert!(output.contains(&reason), "{output}");
}

/// The checksums and the signature are right, but the archive is not the one of its name.
#[test]
fn an_archive_of_another_release_fails() {
    let release = Release::with_script();
    let archive = format!("liyana-{}-{}", version(), target());
    let keep = [&LICENSES[..], &["liyana", "aic"]].concat();
    let other = format!("liyana-v9.9.9-{}", target());
    archive_with_names(&release, &other, &archive, &keep);
    let output = release.check();
    let text = text(&output);
    assert!(!output.status.success(), "{text}");
    let reason = format!("{archive}.tar.gz has no folder {archive}");
    assert!(text.contains(&reason), "{text}");
}

#[test]
fn a_program_of_another_version_fails() {
    let dir = tempdir().expect("tempdir");
    let script = "#!/bin/sh\necho 'liyana 0.0.1'\n";
    let program = write_programs(dir.path(), script, script);
    let output = Release::new(&program).check();
    let text = text(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("the program says `liyana 0.0.1`"), "{text}");
}

#[test]
fn an_old_name_that_starts_another_version_fails() {
    let dir = tempdir().expect("tempdir");
    let new = format!(
        "#!/bin/sh\necho 'liyana {}'\n",
        version().trim_start_matches('v')
    );
    let program = write_programs(dir.path(), &new, "#!/bin/sh\necho 'aic 0.0.1'\n");
    let output = Release::new(&program).check();
    let text = text(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("`aic` says `aic 0.0.1`"), "{text}");
}

#[test]
fn an_archive_needs_both_programs() {
    let dir = tempdir().expect("tempdir");
    let program = write_programs(dir.path(), "#!/bin/sh\n", "#!/bin/sh\n");
    let output = dir.path().join("release");
    let pack = |program: &Path| {
        let packed = release_files(&[
            "pack",
            "--program",
            program.to_str().expect("path"),
            "--version",
            &version(),
            "--target",
            &target(),
            "--output",
            output.to_str().expect("path"),
        ]);
        assert!(!packed.status.success(), "{}", text(&packed));
        assert!(!output.exists(), "nothing is written");
        text(&packed)
    };
    let old = dir.path().join("aic");
    let message = pack(&old);
    assert!(
        message.contains("must have the name `liyana`, not `aic`"),
        "{message}"
    );
    fs::remove_file(&old).expect("remove");
    let message = pack(&program);
    assert!(message.contains("there is no program at"), "{message}");
}

#[test]
fn the_archive_has_the_licenses_and_depends_only_on_its_input() {
    let dir = tempdir().expect("tempdir");
    let program = write_programs(dir.path(), "#!/bin/sh\n", "#!/bin/sh\n");
    let first = Release::new(&program);
    let second = Release::new(&program);
    assert_eq!(
        fs::read(&first.archive).expect("first"),
        fs::read(&second.archive).expect("second")
    );

    let listed = Command::new("tar")
        .arg("-tzf")
        .arg(&first.archive)
        .output()
        .expect("run tar");
    let folder = format!("liyana-{}-{}", version(), target());
    let expected: Vec<String> = [
        "liyana",
        "aic",
        "LICENSE-MIT",
        "LICENSE-APACHE",
        "COPYRIGHT.md",
        "THIRD-PARTY-LICENSES.txt",
        "RUST-LIBRARY-LICENSES.html",
    ]
    .iter()
    .map(|name| format!("{folder}/{name}"))
    .collect();
    let names = String::from_utf8_lossy(&listed.stdout);
    assert_eq!(names.lines().collect::<Vec<_>>(), expected);
}

fn licenses(args: &[&str]) -> Output {
    Command::new("python3")
        .arg("scripts/release/third_party_licenses.py")
        .args(args)
        .current_dir(repo_root())
        .output()
        .expect("run third_party_licenses.py")
}

/// A new dependency with an unknown license or without a text fails here, and
/// not only in a release.
#[test]
fn each_package_in_the_compiler_has_an_accepted_license_and_its_text() {
    let output = licenses(&[]);
    assert!(output.status.success(), "{}", text(&output));
    let list = String::from_utf8(output.stdout).expect("UTF-8");
    let tree = Command::new(env!("CARGO"))
        .args(["tree", "--locked", "--offline", "--color", "never"])
        .args(["--prefix", "none"])
        .args(["-e", "normal,no-proc-macro", "-f", "{p}"])
        .current_dir(repo_root())
        .output()
        .expect("run cargo tree");
    assert!(tree.status.success(), "{}", text(&tree));
    let tree = String::from_utf8(tree.stdout).expect("UTF-8");
    let mut linked: Vec<String> = tree
        .lines()
        .skip(1)
        .map(|line| line.trim_end_matches(" (*)").replacen(" v", " ", 1))
        .collect();
    linked.sort();
    linked.dedup();
    assert!(linked.len() > 10, "{tree}");
    let mut listed: Vec<&str> = list
        .lines()
        .filter_map(|line| line.strip_prefix("- ")?.split(": ").next())
        .collect();
    listed.sort();
    assert_eq!(listed, linked);
    assert_eq!(
        list.matches("Permission is hereby granted, free of charge")
            .count(),
        listed.len(),
        "all packages have the MIT license at the moment"
    );
}

/// A program with packages in folders, so that `cargo` needs no network.
fn program_with(packages: &[(&str, &str, &str, &[(&str, &str)])]) -> TempDir {
    let dir = tempdir().expect("tempdir");
    let mut sections = [String::new(), String::new(), String::new()];
    for (name, section, manifest, files) in packages {
        let folder = dir.path().join(name);
        fs::create_dir_all(folder.join("src")).expect("create package");
        fs::write(folder.join("src/lib.rs"), "").expect("write lib.rs");
        fs::write(
            folder.join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n{manifest}\n"),
        )
        .expect("write manifest");
        for (file, content) in *files {
            fs::write(folder.join(file), content).expect("write license");
        }
        let index = ["dependencies", "dev-dependencies", "build-dependencies"]
            .iter()
            .position(|known| known == section)
            .expect("section");
        sections[index] += &format!("{name} = {{ path = \"{name}\" }}\n");
    }
    fs::create_dir(dir.path().join("src")).expect("create src");
    fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").expect("write main.rs");
    fs::write(
        dir.path().join("Cargo.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"1.0.0\"\n[dependencies]\n{}\
             [dev-dependencies]\n{}[build-dependencies]\n{}",
            sections[0], sections[1], sections[2]
        ),
    )
    .expect("write manifest");
    let lock = Command::new(env!("CARGO"))
        .args(["generate-lockfile", "--offline"])
        .current_dir(dir.path())
        .output()
        .expect("run cargo");
    assert!(lock.status.success(), "{}", text(&lock));
    dir
}

const MIT: &str = "Copyright (c) Somebody\n\nPermission is hereby granted, free of charge, to\n";
const APACHE: &str = "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION\n";
const UNICODE: &str = "UNICODE LICENSE V3\n";

#[test]
fn the_licenses_are_those_of_the_linked_packages_only() {
    let program = program_with(&[
        (
            "choice",
            "dependencies",
            "license = \"Apache-2.0/MIT\"",
            &[("LICENSE-APACHE", APACHE), ("license-mit", MIT)],
        ),
        (
            "both",
            "dependencies",
            "license = \"(MIT OR Apache-2.0) AND Unicode-3.0\"",
            &[
                ("LICENSE-MIT", MIT),
                ("LICENSE-UNICODE", UNICODE),
                ("NOTICE", "Thanks to somebody.\n"),
            ],
        ),
        (
            "macro",
            "dependencies",
            "license = \"GPL-3.0-only\"\n[lib]\nproc-macro = true",
            &[],
        ),
        ("tester", "dev-dependencies", "", &[]),
        ("builder", "build-dependencies", "", &[]),
    ]);
    let manifest = program.path().join("Cargo.toml");
    let output = licenses(&["--manifest-path", manifest.to_str().expect("path")]);
    assert!(output.status.success(), "{}", text(&output));
    let list = String::from_utf8(output.stdout).expect("UTF-8");
    assert!(
        list.contains("\n- both 1.0.0: MIT AND Unicode-3.0\n- choice 1.0.0: MIT\n\n"),
        "{list}"
    );
    assert!(list.contains("Thanks to somebody."), "{list}");
    assert!(list.contains(UNICODE), "{list}");
    assert!(!list.contains(APACHE), "{list}");
}

#[test]
fn a_package_with_an_unknown_license_or_without_a_text_is_an_error() {
    for (manifest, files, reason) in [
        (
            "license = \"GPL-3.0-only AND MIT\"",
            &[("LICENSE", MIT)][..],
            "wrong 1.0.0 has the license `GPL-3.0-only AND MIT`",
        ),
        (
            "license = \"MIT\"",
            &[("LICENSE", APACHE)][..],
            "wrong 1.0.0 has no file with the text of its license MIT",
        ),
        (
            "license-file = \"LICENSE\"",
            &[("LICENSE", MIT)][..],
            "wrong 1.0.0 does not name its license",
        ),
    ] {
        let program = program_with(&[("wrong", "dependencies", manifest, files)]);
        let path = program.path().join("Cargo.toml");
        let output = licenses(&["--manifest-path", path.to_str().expect("path")]);
        let text = text(&output);
        assert!(!output.status.success(), "{text}");
        assert!(text.contains(reason), "{text}");
    }
}

/// A repository of version 1.2.0 with this change log and these files in `changes/`. The
/// scripts look for them in their own repository, so they get one.
fn repository_with(change_log: &str, changes: &[(&str, &str)]) -> TempDir {
    let root = tempdir().expect("tempdir");
    let scripts = root.path().join("scripts/release");
    fs::create_dir_all(&scripts).expect("create folder");
    for name in ["release_files.py", "third_party_licenses.py"] {
        let source = repo_root().join("scripts/release").join(name);
        fs::copy(source, scripts.join(name)).expect("copy script");
    }
    fs::write(root.path().join("CHANGELOG.md"), change_log).expect("write change log");
    fs::create_dir(root.path().join("changes")).expect("create changes/");
    for (name, text) in changes {
        fs::write(root.path().join("changes").join(name), text).expect("write a change");
    }
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname = \"aicore\"\nversion = \"1.2.0\"\n",
    )
    .expect("write manifest");
    root
}

/// Runs the copy of the script in this repository.
fn release_files_of(repository: &TempDir, arguments: &[&str]) -> Output {
    Command::new("python3")
        .arg(repository.path().join("scripts/release/release_files.py"))
        .args(arguments)
        .output()
        .expect("run release_files.py")
}

fn text_of_a_release(folder: &Path, change_log: &str, version: &str) -> Output {
    let folder = folder.to_str().expect("path");
    let repository = ["--version", version, "--repository", "keaz/aicore"];
    release_files_of(
        &repository_with(change_log, &[]),
        &[&["notes", folder][..], &repository].concat(),
    )
}

#[test]
fn the_text_of_a_release_has_its_changes_and_each_file() {
    let release = Release::with_script();
    let changes = "# Change Log\n\nText.\n\n## 1.2.0 (2027-01-15)\n\nNew: [this](docs/a.md#b), \
                   [that](https://example.org/x).\n\n### Known limits\n\nOne.\n\n\
                   ## 1.1.0 (2027-01-02)\n\nOlder.\n";
    let notes = text_of_a_release(&release.folder(), changes, "v1.2.0");
    assert!(notes.status.success(), "{}", text(&notes));
    let notes = text(&notes);
    let base = "https://github.com/keaz/aicore/blob/v1.2.0";
    let first = format!(
        "New: [this]({base}/docs/a.md#b), [that](https://example.org/x).\n\n### Known limits\n\nOne.\n\n\
         ## Check your download\n"
    );
    assert!(notes.starts_with(&first), "{notes}");
    assert!(!notes.contains("Older."), "{notes}");
    let name = release.archive.file_name().expect("name").to_string_lossy();
    assert!(notes.contains(&format!("| `{name}` | `")), "{notes}");
    assert!(notes.contains(&format!("{base}/{PAGE}")), "{notes}");
    assert!(!notes.contains("attestations.jsonl"), "{notes}");
}

/// A run by hand has a version such as `vtest-7`, and takes the newest section.
#[test]
fn a_version_that_is_not_ready_has_no_text() {
    let release = Release::with_script();
    let folder = release.folder();
    let open = "# Change Log\n\n## 1.2.0 (not released yet)\n\nNew.\n";
    let test_run = text_of_a_release(&folder, open, "vtest-7");
    assert!(test_run.status.success(), "{}", text(&test_run));
    assert!(text(&test_run).starts_with("New.\n"), "{}", text(&test_run));
    for (changes, version, reason) in [
        (open, "v1.2.0", "CHANGELOG.md has no date for 1.2.0"),
        (open, "v1.3.0", "CHANGELOG.md has no section `## 1.3.0"),
        (
            "## 1.3.0 (2027-01-15)\n\nNew.\n",
            "v1.3.0",
            "Cargo.toml has another version than 1.3.0",
        ),
    ] {
        let output = text_of_a_release(&folder, changes, version);
        assert!(!output.status.success(), "{}", text(&output));
        assert!(text(&output).contains(reason), "{}", text(&output));
    }
}

const OLD_CHANGE_LOG: &str = "# Change Log\n\nText.\n\n## 1.1.0 (2027-01-02)\n\nOlder.\n";

/// Each change has a file of its own until the release.
#[test]
fn a_release_moves_the_files_of_the_changes_into_the_change_log() {
    let repository = repository_with(
        OLD_CHANGE_LOG,
        &[
            ("README.md", "How to write a change.\n"),
            (
                "std-vec-sort.md",
                "- `vec.sort` is faster ([rules](../docs/a.md#b)).\n| `less` runs more often. | Nothing. |\n",
            ),
            ("build-cache.md", "- A cache.\n"),
        ],
    );
    let changes = ["changes", "--repository", "keaz/aicore", "--version"];
    let test_run = release_files_of(&repository, &[&changes[..], &["vtest-7"]].concat());
    assert!(
        text(&test_run).starts_with("### What is new\n\n- A cache.\n- `vec.sort`"),
        "{}",
        text(&test_run)
    );
    let too_early = release_files_of(&repository, &[&changes[..], &["v1.2.0"]].concat());
    assert!(!too_early.status.success());
    assert!(
        text(&too_early).contains("changes/build-cache.md is not in CHANGELOG.md yet"),
        "{}",
        text(&too_early)
    );

    let collect = ["collect", "--version", "v1.2.0", "--date", "2027-01-15"];
    let collected = release_files_of(&repository, &collect);
    assert!(collected.status.success(), "{}", text(&collected));
    assert_eq!(
        fs::read_to_string(repository.path().join("CHANGELOG.md")).expect("read change log"),
        "# Change Log\n\nText.\n\n## 1.2.0 (2027-01-15)\n\n### What is new\n\n- A cache.\n\
         - `vec.sort` is faster ([rules](docs/a.md#b)).\n\n### Changes that break older programs\n\n\
         | Change | What to do |\n|---|---|\n| `less` runs more often. | Nothing. |\n\n\
         ## 1.1.0 (2027-01-02)\n\nOlder.\n"
    );
    let left = fs::read_dir(repository.path().join("changes"))
        .expect("read changes/")
        .map(|entry| entry.expect("entry").file_name())
        .collect::<Vec<_>>();
    assert_eq!(left, ["README.md"]);
    let ready = release_files_of(&repository, &[&changes[..], &["v1.2.0"]].concat());
    assert!(ready.status.success(), "{}", text(&ready));

    let again = release_files_of(&repository, &collect);
    assert!(text(&again).contains("there are no files in changes/"));
}

#[test]
fn a_file_of_a_change_has_one_of_two_forms() {
    for (name, change, reason) in [
        (
            "a.md",
            "- One line\nand a second one.\n",
            "changes/a.md:2: write",
        ),
        ("a.md", "## A heading\n", "changes/a.md:1: write"),
        ("a.md", "| Only one cell. |\n", "changes/a.md:1: write"),
        ("a.md", "\n", "changes/a.md is empty"),
        (
            "A_b.md",
            "- New.\n",
            "changes/A_b.md: a name has small letters",
        ),
        (
            "a.txt",
            "- New.\n",
            "changes/a.txt: a name has small letters",
        ),
    ] {
        let output = release_files_of(
            &repository_with(OLD_CHANGE_LOG, &[(name, change)]),
            &["open"],
        );
        assert!(!output.status.success(), "{}", text(&output));
        assert!(text(&output).contains(reason), "{}", text(&output));
    }
}

/// The commands of a text, one per line, without the `\` of a long command.
fn commands(text: &str) -> Vec<String> {
    text.replace("\\\n", " ")
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// The release workflow runs the script, so the page is tested with it.
#[test]
fn the_script_uses_the_commands_of_the_page() {
    let page = commands(&read(PAGE));
    let script = commands(&read(CHECK));
    for start in [
        "shasum ",
        "sha256sum ",
        "gh attestation verify ",
        "tar ",
        "xattr -dr ",
        "liyana setup",
        "liyana init ",
        "liyana check ",
        "liyana run ",
    ] {
        let of_page: Vec<_> = page.iter().filter(|line| line.starts_with(start)).collect();
        assert_eq!(of_page.len(), 1, "commands of the page with `{start}`");
        assert!(
            script.contains(of_page[0]),
            "the script does not run `{}`",
            of_page[0]
        );
    }
}

/// The text of one job of the release workflow.
fn job<'a>(workflow: &'a str, name: &str) -> &'a str {
    let start = workflow
        .find(&format!("\n  {name}:\n"))
        .unwrap_or_else(|| panic!("no job {name}"));
    let rest = &workflow[start + 1..];
    let end = rest
        .match_indices("\n  ")
        .find(|(at, _)| rest[at + 3..].starts_with(|c: char| c.is_ascii_lowercase()))
        .map_or(rest.len(), |(at, _)| at);
    &rest[..end]
}

#[test]
fn the_workflow_attests_the_files_and_checks_them_before_it_publishes() {
    let workflow = read(".github/workflows/release.yml");
    let build = job(&workflow, "release-build");
    assert!(build.contains("id-token: write"), "{build}");
    assert!(build.contains("attestations: write"), "{build}");
    assert!(build.contains("uses: actions/attest@v"), "{build}");

    // A mistake there would show up only after hours.
    let preflight = job(&workflow, "release-preflight");
    let first = preflight.find("release_files.py changes").expect("changes");
    assert!(
        first < preflight.find("make ci").expect("make ci"),
        "{preflight}"
    );

    let check = job(&workflow, "release-check");
    // The program must not find the sources that it was built from.
    assert!(check.contains("path: check"), "{check}");
    assert!(check.contains("needs: release-files"), "{check}");
    assert!(check.contains(&format!("{CHECK} release")), "{check}");
    // A user has no token and no secret.
    assert!(!check.contains("github.token"), "{check}");
    assert!(!check.contains("GH_TOKEN"), "{check}");

    let publish = job(&workflow, "release-publish");
    assert!(publish.contains("needs: release-check"), "{publish}");
    assert!(!workflow.contains("secrets."), "a secret in the workflow");
}

/// Without z3, `make ci` passes and leaves out the solver tests.
#[test]
fn a_release_runs_the_solver_tests() {
    let step_with_z3 = |name: &str, end: &str| {
        let workflow = read(&format!(".github/workflows/{name}"));
        let (_, rest) = workflow.split_once("- name: Install z3\n").expect("z3");
        let (step, rest) = rest.split_once(end).expect(end);
        assert!(rest.contains("LIYANA_REQUIRE_Z3: \"1\""), "{name}");
        step.trim_end().to_string()
    };
    assert_eq!(
        step_with_z3("release.yml", "      # Without these,"),
        step_with_z3("ci.yml", "      - name: Solver checks")
    );
}

/// Windows is not supported, so its jobs run only when somebody asks for them.
#[test]
fn a_tag_and_a_push_do_not_run_windows() {
    for name in ["release.yml", "ci.yml"] {
        let workflow = read(&format!(".github/workflows/{name}"));
        for (at, _) in workflow.match_indices("windows-latest\"") {
            let line = workflow[..at].rsplit('\n').next().expect("line");
            assert!(line.contains("inputs.windows && '["), "{name}: {line}");
        }
        if let Some(at) = workflow.find("runs-on: windows-latest") {
            let job = &workflow[..at];
            assert!(
                job.trim_end().ends_with("if: inputs.windows"),
                "{name}: {job}"
            );
        }
    }
}
