//! The workflows of GitHub: `CI Status Summary` is green only when each job passed, a job
//! that got no machine starts again, and a release never goes out without one of its jobs.
//!
//! `scripts/ci/ci_jobs.py` reads GitHub with `gh`. Here `gh` is a small shell script that
//! answers from files and writes down what it was asked.

#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

const GH: &str = r#"#!/bin/sh
echo "$*" >> "$GH_FOLDER/asked"
case "$2" in
*/rerun-failed-jobs) exit 0 ;;
esac
cat "$GH_FOLDER/$(echo "$2" | sed 's/[?].*//; s#^repos/a/b/actions/##; s#/#_#g').json"
"#;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

struct GitHub {
    folder: TempDir,
}

impl GitHub {
    fn new() -> Self {
        let folder = tempdir().expect("a folder");
        let gh = folder.path().join("gh");
        fs::write(&gh, GH).expect("write gh");
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).expect("make gh a program");
        GitHub { folder }
    }

    /// What `gh` answers for a path behind `repos/a/b/actions/`.
    fn answer(&self, path: &str, value: &Value) -> &Self {
        let name = format!("{}.json", path.replace('/', "_"));
        fs::write(self.folder.path().join(name), value.to_string()).expect("write an answer");
        self
    }

    /// Runs the script. `needs` has the results of the jobs that the summary waits for.
    fn run(&self, command: &str, attempt: &str, needs: &Value) -> Output {
        let path = std::env::var("PATH").expect("PATH");
        Command::new("python3")
            .arg(root().join("scripts/ci/ci_jobs.py"))
            .arg(command)
            .env("PATH", format!("{}:{path}", self.folder.path().display()))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("GH_FOLDER", self.folder.path())
            .env("GITHUB_REPOSITORY", "a/b")
            .env("GITHUB_RUN_ID", "7")
            .env("GITHUB_RUN_ATTEMPT", attempt)
            .env("GITHUB_STEP_SUMMARY", self.folder.path().join("page"))
            .env("NEEDS", needs.to_string())
            .output()
            .expect("run ci_jobs.py")
    }

    /// The runs that the script started again.
    fn started_again(&self) -> Vec<String> {
        let asked = fs::read_to_string(self.folder.path().join("asked")).expect("requests");
        let starts = asked.lines().filter(|line| line.contains("--method POST"));
        starts
            .map(|line| line.split('/').rev().nth(1).expect("a run").to_string())
            .collect()
    }
}

fn job(name: &str, conclusion: &str, steps: usize) -> Value {
    let steps = vec![json!({}); steps];
    json!({ "name": name, "conclusion": conclusion, "steps": steps })
}

fn needs(results: &[(&str, &str)]) -> Value {
    let jobs = results
        .iter()
        .map(|(name, result)| (name.to_string(), json!({ "result": result, "outputs": {} })));
    Value::Object(jobs.collect())
}

fn text(output: &Output) -> String {
    let texts = [&output.stdout, &output.stderr];
    texts.map(|text| String::from_utf8_lossy(text)).concat()
}

#[test]
fn the_summary_is_green_only_when_each_job_passed() {
    let github = GitHub::new();
    let jobs = [
        job("Quality", "success", 3),
        job("Tests (macos-latest)", "cancelled", 0),
        job("CI Status Summary", "failure", 3),
    ];
    github.answer("runs/7/attempts/1/jobs", &json!({ "jobs": jobs }));
    let all = github.run(
        "summary",
        "1",
        &needs(&[("quality", "success"), ("tests", "success")]),
    );
    assert_eq!(all.status.code(), Some(0), "{}", text(&all));
    assert!(!text(&all).contains("::"), "{}", text(&all));
    for result in ["failure", "cancelled", "skipped", "a new result"] {
        let output = github.run(
            "summary",
            "1",
            &needs(&[("quality", "success"), ("tests", result)]),
        );
        assert_eq!(output.status.code(), Some(1), "{result}: {}", text(&output));
    }
    let nothing = github.run("summary", "1", &json!({}));
    assert_eq!(nothing.status.code(), Some(1), "{}", text(&nothing));
}

#[test]
fn the_summary_says_which_job_never_started() {
    let github = GitHub::new();
    let jobs = [
        job("Tests (ubuntu-latest)", "failure", 9),
        job("Tests (macos-latest)", "cancelled", 0),
        job("Slow", "cancelled", 4),
    ];
    github.answer("runs/7/attempts/1/jobs", &json!({ "jobs": jobs }));
    github.answer("runs/7/attempts/5/jobs", &json!({ "jobs": jobs }));
    let results = needs(&[("tests", "failure"), ("slow", "cancelled")]);
    let first = text(&github.run("summary", "1", &results));
    let lost = "::error title=Not tested, because the job never started::Tests (macos-latest). ";
    for line in [
        "::error title=Failed::Tests (ubuntu-latest).\n",
        lost,
        "::error title=Stopped before the end::Slow.\n",
        "The workflow `Repeat Lost Jobs` starts them again",
    ] {
        assert!(first.contains(line), "{line}\n{first}");
    }
    // Nothing starts them again after the last attempt.
    let last = text(&github.run("summary", "5", &results));
    assert!(last.contains("`gh run rerun 7 --failed`"), "{last}");
    let page = fs::read_to_string(github.folder.path().join("page")).expect("the page of the run");
    assert!(
        page.contains("- **Failed:** Tests (ubuntu-latest)."),
        "{page}"
    );
}

#[test]
fn the_summary_names_a_failure_that_it_does_not_count() {
    let github = GitHub::new();
    let jobs = [job("Quality", "success", 3), job("Windows", "failure", 5)];
    github.answer("runs/7/attempts/1/jobs", &json!({ "jobs": jobs }));
    let output = github.run("summary", "1", &needs(&[("quality", "success")]));
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    let warning = "::warning title=Not a part of this check::Windows.\n";
    assert!(text(&output).contains(warning), "{}", text(&output));
}

/// The list of the jobs only explains the result.
#[test]
fn the_summary_does_not_need_the_list_of_jobs() {
    let github = GitHub::new();
    let good = github.run("summary", "1", &needs(&[("quality", "success")]));
    assert_eq!(good.status.code(), Some(0), "{}", text(&good));
    let bad = github.run("summary", "1", &needs(&[("tests", "cancelled")]));
    assert_eq!(bad.status.code(), Some(1), "{}", text(&bad));
    let line = "::error title=Not passed::tests (cancelled)\n";
    assert!(text(&bad).contains(line), "{}", text(&bad));
}

#[test]
fn only_a_run_that_lost_a_job_and_failed_nothing_starts_again() {
    let github = GitHub::new();
    let run = |id: u32, workflow: &str, event: &str, branch: &str, attempt: u32| {
        json!({
            "id": id, "name": workflow, "path": format!(".github/workflows/{workflow}.yml"),
            "event": event, "head_branch": branch, "head_repository": { "id": 1 },
            "run_attempt": attempt, "conclusion": "failure",
        })
    };
    let lost = [
        job("Quality", "success", 3),
        job("Tests (macos-latest)", "cancelled", 0),
        job("Build", "skipped", 0),
        job("CI Status Summary", "failure", 3),
    ];
    let failed = [job("Tests", "failure", 3), job("Build", "cancelled", 0)];
    let stopped = [job("Tests", "cancelled", 3), job("Build", "cancelled", 0)];
    let runs = [
        (run(1, "ci", "push", "main", 1), &lost[..]),
        (run(2, "ci", "push", "main", 4), &lost),
        (run(3, "ci", "pull_request", "fix", 1), &failed),
        (run(4, "packages", "schedule", "main", 1), &stopped),
        (run(5, "nightly-fuzz", "schedule", "main", 5), &lost),
        (run(6, "release", "push", "v1.0.0", 1), &lost),
        (run(8, "release", "workflow_dispatch", "main", 1), &lost),
        (run(9, "security", "push", "main", 1), &lost),
    ];
    for (run, jobs) in &runs {
        let path = format!("runs/{}/attempts/{}/jobs", run["id"], run["run_attempt"]);
        github.answer(&path, &json!({ "jobs": jobs }));
    }
    let all = runs.iter().map(|(run, _)| run).collect::<Vec<_>>();
    github.answer("runs", &json!({ "workflow_runs": all }));
    // A branch with the same name in a fork says nothing about this one.
    let mut of_a_fork = run(99, "ci", "pull_request", "main", 1);
    of_a_fork["head_repository"]["id"] = json!(2);
    let of_ci = json!({ "workflow_runs": [of_a_fork, all[1], all[0]] });
    github.answer("workflows/ci.yml/runs", &of_ci);
    let of_release = json!({ "workflow_runs": [all[6], all[5]] });
    github.answer("workflows/release.yml/runs", &of_release);

    let output = github.run("repeat", "1", &json!({}));
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert_eq!(github.started_again(), ["2", "8"], "{}", text(&output));
    for reason in [
        "run 1 of main, attempt 1: left as it is, run 2 is newer",
        "run 3 of fix, attempt 1: left as it is, another job did not pass: Tests",
        "run 4 of main, attempt 1: left as it is, another job did not pass: Tests",
        "run 5 of main, attempt 5: left as it is, it started 5 times: Tests (macos-latest)",
        "run 6 of v1.0.0, attempt 1: left as it is, it publishes a release",
    ] {
        assert!(
            text(&output).contains(reason),
            "{reason}\n{}",
            text(&output)
        );
    }
    assert!(!text(&output).contains("security"), "{}", text(&output));
}

fn workflow(name: &str) -> String {
    let path = root().join(".github/workflows").join(name);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The name and the text of each job.
fn jobs(workflow: &str) -> Vec<(String, String)> {
    let (_, text) = workflow.split_once("\njobs:\n").expect("jobs");
    let mut jobs: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let name = line
            .strip_prefix("  ")
            .and_then(|line| line.strip_suffix(':'));
        match name.filter(|name| !name.starts_with([' ', '#'])) {
            Some(name) => jobs.push((name.to_string(), String::new())),
            None => {
                if let Some((_, text)) = jobs.last_mut() {
                    text.push_str(line);
                    text.push('\n');
                }
            }
        }
    }
    jobs
}

/// The jobs that a job waits for.
fn waits_for(job: &str) -> BTreeSet<String> {
    let mut lines = job
        .lines()
        .skip_while(|line| !line.starts_with("    needs:"));
    let first = lines.next().map_or("", |line| &line["    needs:".len()..]);
    let list = lines.map_while(|line| line.strip_prefix("      - "));
    let names = list.chain([first]).map(str::trim);
    let names = names.filter(|name| !name.is_empty());
    names.map(str::to_string).collect()
}

#[test]
fn the_required_check_waits_for_each_supported_job() {
    let ci = workflow("ci.yml");
    let jobs = jobs(&ci);
    let (_, summary) = jobs
        .iter()
        .find(|(name, _)| name == "status-summary")
        .expect("a summary");
    // A skipped job would count as passed for the branch rule of GitHub.
    assert!(summary.contains("    if: always()\n"), "{summary}");
    assert!(
        summary.contains("    name: CI Status Summary\n"),
        "{summary}"
    );
    assert!(summary.contains("ci_jobs.py summary"), "{summary}");
    let others = jobs.iter().map(|(name, _)| name.as_str());
    let others =
        others.filter(|name| !["status-summary", "execution-windows-smoke"].contains(name));
    let waits = waits_for(summary);
    assert_eq!(
        waits.iter().map(String::as_str).collect::<BTreeSet<_>>(),
        others.collect()
    );
    assert!(waits.len() >= 8, "{waits:?}");
    assert!(!ci.contains("continue-on-error"));
}

#[test]
fn a_push_does_not_stop_a_run_of_main() {
    let only_for_pull_requests =
        "  cancel-in-progress: ${{ github.event_name == 'pull_request' }}\n";
    for name in ["ci.yml", "security.yml"] {
        let text = workflow(name);
        assert!(text.contains(only_for_pull_requests), "{name}");
        assert_eq!(text.matches("cancel-in-progress").count(), 1, "{name}");
    }
}

/// A job that failed, was skipped or never started stops everything that waits for it, as
/// long as no job on the way has a condition that says something else.
#[test]
fn a_release_needs_each_of_its_jobs() {
    let release = workflow("release.yml");
    let jobs = jobs(&release);
    let text_of = |name: &str| {
        let job = jobs.iter().find(|(job, _)| job == name);
        &job.unwrap_or_else(|| panic!("no job {name}")).1
    };
    let mut open = vec!["release-publish".to_string()];
    let mut seen = BTreeSet::new();
    while let Some(name) = open.pop() {
        open.extend(waits_for(text_of(&name)));
        seen.insert(name);
    }
    let all = jobs.iter().map(|(name, _)| name.clone());
    assert_eq!(seen, all.collect());
    for word in ["always()", "cancelled()", "failure()", "continue-on-error"] {
        for (name, text) in &jobs {
            // A step may keep its reports, but no job goes on after a failure.
            let of_the_job = text.lines().filter(|line| !line.starts_with("     "));
            assert!(
                !of_the_job.clone().any(|line| line.contains(word)),
                "{name}: {word}"
            );
        }
    }
    assert!(!release.contains("continue-on-error"));
}

/// A run of the nightly tests is a full run only with 50,000 programs on each system, and only
/// when no program is one that another part or another run has.
#[test]
fn the_parts_of_the_memory_fuzz_are_a_full_run_without_a_seed_twice() {
    const OF_A_RUN: u64 = 100_000;
    const OF_A_SYSTEM: u64 = 50_000;
    let nightly = workflow("nightly-fuzz.yml");
    let job = nightly
        .split_once("  memory-fuzz:\n")
        .and_then(|(_, rest)| rest.split_once("  sanitizers:\n"))
        .expect("the job")
        .0;
    for line in [
        "RUN: ${{ github.run_number }}",
        "FIRST: ${{ matrix.first }}",
        "COUNT: ${{ matrix.count }}",
        "MEMORY_FUZZ_COUNT=\"$COUNT\"",
        &format!("MEMORY_FUZZ_FIRST_SEED=\"$((RUN * {OF_A_RUN} + FIRST))\""),
    ] {
        assert!(job.contains(line), "{line}");
    }

    // Each part starts where the one before it ends, and the last one ends before the seeds
    // of the next run.
    let rows = job.lines().filter_map(|line| {
        let row = line.trim().strip_prefix("- { os: ")?.strip_suffix(" }")?;
        let (system, row) = row.split_once(", part: ")?;
        let (part, row) = row.split_once(", first: ")?;
        let (first, count) = row.split_once(", count: ")?;
        let number = |text: &str| text.parse::<u64>().expect("a number");
        Some((system, number(part), number(first), number(count)))
    });
    let rows = rows.collect::<Vec<_>>();
    assert_eq!(
        rows.len(),
        job.matches("os: ").count(),
        "each part has a row"
    );
    let mut next = 0;
    let mut programs = BTreeMap::new();
    for (index, (system, part, first, count)) in rows.iter().enumerate() {
        assert_eq!((*part, *first), (index as u64, next));
        next += count;
        *programs.entry(*system).or_insert(0) += count;
    }
    assert_eq!(next, OF_A_RUN);
    let full = BTreeMap::from([
        ("macos-latest", OF_A_SYSTEM),
        ("ubuntu-latest", OF_A_SYSTEM),
    ]);
    assert_eq!(programs, full);

    // A part that fails or reaches its time limit still uploads its programs.
    let upload = job.split_once("Upload failing programs").expect("a step").1;
    for line in [
        "if: always()",
        "name: memory-fuzz-${{ matrix.os }}-${{ matrix.part }}",
        "path: target/e8/memory-fuzz",
    ] {
        assert!(upload.contains(line), "{line}");
    }

    // The document counts the jobs of the workflow: the parts, two with the other memory
    // gates, and the parser fuzz.
    let gates = fs::read_to_string(root().join("docs/verification-quality/memory-gates.md"))
        .expect("read the document");
    let jobs = format!("all {} jobs are green", rows.len() + 3);
    assert!(gates.contains(&jobs), "{jobs}");
}

#[test]
fn the_repeat_knows_the_workflows_and_runs_no_code_of_a_pull_request() {
    let repeat = workflow("repeat-lost-jobs.yml");
    let mut names = Vec::new();
    for file in [
        "ci.yml",
        "nightly-fuzz.yml",
        "nightly-speed.yml",
        "packages.yml",
        "release.yml",
    ] {
        let script = root().join("scripts/ci/ci_jobs.py");
        let script = fs::read_to_string(script).expect("read the script");
        assert!(script.contains(&format!("\"{file}\"")), "{file}");
        let text = workflow(file);
        let name = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("name: "));
        names.push(name.expect("a name").to_string());
    }
    let list = format!("    workflows: [{}]\n", names.join(", "));
    assert!(repeat.contains(&list), "{list}");
    assert!(repeat.contains("\npermissions: {}\n"), "{repeat}");
    // `ref:` would be a checkout of something else than the default branch.
    for word in ["ref:", "head_sha", "head_branch", "secrets."] {
        assert!(!repeat.contains(word), "{word}");
    }
}
