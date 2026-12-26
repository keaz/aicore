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

    /// The same with a script that says that it is `aic`.
    fn with_script() -> Release {
        let dir = tempdir().expect("tempdir");
        let program = dir.path().join("aic");
        write_program(&program, "#!/bin/sh\necho \"started\"\nexit 9\n");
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
        let path = format!(
            "{}:{}",
            self.dir.path().join("bin").display(),
            std::env::var("PATH").expect("PATH")
        );
        Command::new(repo_root().join(CHECK))
            .arg(self.folder())
            .args([version(), target()])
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
/// folder is empty, so this is a computer that never had `aic`.
#[test]
fn a_user_can_check_install_and_use_a_download() {
    let release = Release::new(Path::new(support::aic()));
    let output = release.check();
    let text = text(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("installed AICore standard library"), "{text}");
    assert!(text.contains("check: ok"), "{text}");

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

#[test]
fn a_program_of_another_version_fails() {
    let dir = tempdir().expect("tempdir");
    let program = dir.path().join("aic");
    write_program(&program, "#!/bin/sh\necho 'aic 0.0.1'\n");
    let output = Release::new(&program).check();
    let text = text(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("the program says `aic 0.0.1`"), "{text}");
}

#[test]
fn the_archive_has_the_licenses_and_depends_only_on_its_input() {
    let dir = tempdir().expect("tempdir");
    let program = dir.path().join("aic");
    write_program(&program, "#!/bin/sh\n");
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
    let folder = format!("aicore-{}-{}", version(), target());
    let expected: Vec<String> = [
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
        .args(["tree", "--locked", "--offline", "--prefix", "none"])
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

#[test]
fn the_text_of_a_release_names_each_file_and_the_page() {
    let release = Release::with_script();
    let notes = release_files(&[
        "notes",
        release.folder().to_str().expect("path"),
        "--version",
        "v0.1.0",
        "--repository",
        "keaz/aicore",
    ]);
    let notes = text(&notes);
    let name = release.archive.file_name().expect("name").to_string_lossy();
    assert!(notes.contains(&format!("| `{name}` | `")), "{notes}");
    assert!(
        notes.contains(&format!(
            "https://github.com/keaz/aicore/blob/v0.1.0/{PAGE}"
        )),
        "{notes}"
    );
    assert!(!notes.contains("attestations.jsonl"), "{notes}");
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
        "aic setup",
        "aic init ",
        "aic check ",
        "aic run ",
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

    let check = job(&workflow, "release-check");
    assert!(check.contains("needs: release-files"), "{check}");
    assert!(check.contains(&format!("{CHECK} release")), "{check}");
    // A user has no token and no secret.
    assert!(!check.contains("github.token"), "{check}");
    assert!(!check.contains("GH_TOKEN"), "{check}");

    let publish = job(&workflow, "release-publish");
    assert!(publish.contains("needs: release-check"), "{publish}");
    assert!(!workflow.contains("secrets."), "a secret in the workflow");
}
