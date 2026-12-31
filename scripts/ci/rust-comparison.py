#!/usr/bin/env python3
"""Compares Liyana programs with the same programs in Rust, for a named set and profile (#656).

    rust-comparison.py list                          show the sets and the profiles
    rust-comparison.py run --set SET --profile PROFILE    measure, and write a report
    rust-comparison.py compare BEFORE AFTER          compare two reports that fit together
    rust-comparison.py check-work --set SET          check that both programs of each pair
                                                     follow a change of their amount of work
    rust-comparison.py check-sources                 check the sources that must not change

`benchmarks/comparison/manifest.json` has the sets, the profiles, the programs and what they
print. This is no gate: a slower program does not make it fail. `program-speed.py` compares
with a baseline. docs/verification-quality/rust-comparison.md says how to read the numbers.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import re
import resource
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import dataclass, field, replace
from pathlib import Path

import example_programs as examples
import gate_report
import liyana_names
import speed_gate
from gate_report import Result, failed

FORMAT = "rust-comparison-1"
FOLDER = examples.ROOT / "benchmarks/comparison"
RESULTS = examples.ROOT / "target/e8/rust-comparison"
SPEED = examples.ROOT / "benchmarks/speed"

SIDES = ("aic", "rust")
UNITS = {
    "user_cpu": "seconds",
    "system_cpu": "seconds",
    "elapsed": "seconds",
    "peak_rss": "bytes",
    "instructions": "count",
    "cycles": "count",
}
TIMES = ("user_cpu", "system_cpu", "elapsed", "peak_rss")
COUNTS = ("instructions", "cycles")
# The time in the system is often 0, so it has no useful average.
AVERAGED = ("user_cpu", "elapsed", "peak_rss", "instructions", "cycles")
STATISTICS = {"median": statistics.median, "best": min}
ORDER = "all rounds with times, then all with counts; in turns through the pairs; Liyana first in even rounds"
# When the middle half of the runs is further apart, the number is noisy.
NOISE_LIMIT = 0.05


@dataclass(frozen=True)
class Case:
    name: str
    aic: Path
    rust: Path
    output: str
    # The numbers in both sources that say how much work there is, and other values for
    # them when 10% more does not change the output.
    work: dict[str, int]
    changed: dict[str, int]
    # Work that the output does not show, so `check-work` cannot check it.
    not_in_output: dict[str, int]
    origin: str
    # Other numbers that change together with one of the work, such as the last index.
    also: dict[str, dict[int, int]] = field(default_factory=dict)
    # `rustc` builds the program without cargo and without a crate.
    is_direct: bool = False
    # For sources that must not change.
    sha256: dict[str, str] | None = None

    @property
    def crate(self) -> Path:
        return self.rust.parent.parent.parent

    def fingerprints(self) -> dict:
        crate = [self.crate / "Cargo.toml", self.crate / "Cargo.lock"]
        found = {"aic": digest(self.aic), "rust": digest(self.rust)}
        found["crate"] = None if self.is_direct else digest(*crate)
        return {**found, "sha256": self.sha256} if self.sha256 else found

    def wrong_sources(self, set_name: str) -> list[str]:
        """The sources that must not change, and did."""
        wrong = []
        for side, expected in (self.sha256 or {}).items():
            file = getattr(self, side)
            if not file.is_file():
                wrong.append(f"{file.name} of the set {set_name} is missing")
            elif hashlib.sha256(file.read_bytes()).hexdigest() != expected:
                wrong.append(f"{file.name} of the set {set_name} is not the source of the comparison")
        return wrong


def digest(*files: Path) -> str:
    found = hashlib.sha256()
    for file in files:
        content = file.read_bytes()
        found.update(f"{liyana_names.name_in_fingerprint(file)} {len(content)}\n".encode())
        found.update(content)
    return found.hexdigest()


def read_manifest() -> dict:
    return json.loads((FOLDER / "manifest.json").read_text(encoding="utf-8"))


def case_of(name: str, entry: dict, outputs: dict[str, str]) -> Case:
    folder = examples.ROOT / entry["folder"]
    is_direct = entry.get("rust_build") == "rustc"
    # `benchmarks/speed` has its Rust programs next to it. The others are in one crate.
    crate = folder / "rust" if folder == SPEED else FOLDER / "rust"
    output = entry["output"] if "output" in entry else outputs[name]
    return Case(
        name,
        liyana_names.same(folder / f"{name}.aic"),
        (folder if is_direct else crate / "src/bin") / f"{name}.rs",
        output,
        entry["work"],
        entry.get("changed", {}),
        entry.get("not_in_output", {}),
        entry["origin"],
        {what: {int(old): new for old, new in it.items()} for what, it in entry.get("also", {}).items()},
        is_direct,
        entry.get("sha256"),
    )


def entries_of(manifest: dict, set_name: str) -> dict[str, dict]:
    """The programs of a set. A set with its own ones can use a name that another set has too."""
    found = manifest["sets"][set_name]
    return found.get("own_cases") or {name: manifest["cases"][name] for name in found["cases"]}


def cases_of(manifest: dict, set_name: str) -> list[Case]:
    outputs = json.loads(SPEED.with_suffix(".json").read_text(encoding="utf-8"))["outputs"]
    return [case_of(name, entry, outputs) for name, entry in entries_of(manifest, set_name).items()]


def checked_cases_of(manifest: dict, set_name: str) -> list[Case]:
    cases = cases_of(manifest, set_name)
    if wrong := [reason for case in cases for reason in case.wrong_sources(set_name)]:
        raise failed("; ".join(wrong))
    return cases


def helper(name: str, is_direct: bool) -> Case:
    """A program that no set has."""
    aic = liyana_names.same(FOLDER / f"programs/{name}.aic")
    rust = FOLDER / f"rust/src/bin/{name}.rs"
    return Case(name, aic, rust, "", {}, {}, {}, "", is_direct=is_direct)


@dataclass
class Builder:
    """Builds both programs of a pair."""

    aic: str
    std: Path
    profile: dict
    scratch: Path

    def build_aic(self, case: Case) -> Path:
        program = self.scratch / f"{case.name}-aic"
        arguments = ("build", str(case.aic), "--release", "-o", str(program))
        env = liyana_names.for_any_compiler({"STD_ROOT": str(self.std)})
        try:
            result = examples.run_aic(self.aic, *arguments, scratch=self.scratch, env=env)
        except subprocess.TimeoutExpired:
            raise failed(f"{case.aic.name}: the build did not end") from None
        if result.returncode != 0:
            raise failed(f"{case.aic.name} does not compile: {gate_report.first_error(result)}")
        return program

    def rustc_options(self) -> list[str]:
        checks = "yes" if self.profile["overflow_checks"] else "no"
        return ["-C", f"opt-level={self.profile['opt_level']}", "-C", f"overflow-checks={checks}"]

    def commands(self, is_direct: bool) -> dict[str, str]:
        """How both programs of a pair are built, for the report."""
        options = " ".join(self.rustc_options())
        if is_direct:
            rust = f"rustc {options} NAME.rs -o PROGRAM"
        else:
            rust = f"cargo build --release --locked --bin NAME, with the settings {options}"
        return {"aic": "liyana build NAME --release -o PROGRAM", "rust": rust}

    def build_rust(self, case: Case) -> Path:
        if case.is_direct:
            program = self.scratch / f"{case.name}-rust"
            command = ["rustc", *self.rustc_options(), str(case.rust), "-o", str(program)]
            result = subprocess.run(command, capture_output=True)
            if result.returncode != 0:
                raise failed(f"{case.rust.name} does not compile: {gate_report.first_error(result)}")
            return program
        # One folder for each profile and crate. Two crates can have a program with one name.
        target = RESULTS / "cargo" / self.settings() / case.crate.parent.name
        command = ["cargo", "build", "--release", "--locked", "--bin", case.name]
        command += ["--manifest-path", str(case.crate / "Cargo.toml"), "--target-dir", str(target)]
        checks = "true" if self.profile["overflow_checks"] else "false"
        env = {
            **os.environ,
            "CARGO_PROFILE_RELEASE_OPT_LEVEL": str(self.profile["opt_level"]),
            "CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS": checks,
        }
        # These would change the build without a trace in the report.
        for name in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_RUSTFLAGS", "CARGO_BUILD_TARGET"):
            env.pop(name, None)
        result = subprocess.run(command, capture_output=True, env=env)
        if result.returncode != 0:
            raise failed(f"{case.rust.name} does not compile: {gate_report.first_error(result)}")
        program = self.scratch / f"{case.name}-rust"
        shutil.copy2(target / "release" / case.name, program)
        return program

    def settings(self) -> str:
        return f"o{self.profile['opt_level']}-{'checked' if self.profile['overflow_checks'] else 'wrapping'}"

    def build(self, case: Case) -> dict[str, Path]:
        return {"aic": self.build_aic(case), "rust": self.build_rust(case)}


def launch(program: Path) -> tuple[int, str, str, dict[str, float]]:
    """Runs the program once, without a shell or a tool around it. Returns its exit code,
    its output, its errors and what the system says about it."""
    env = {name: value for name, value in os.environ.items() if name != "MallocNanoZone"}
    env["TMPDIR"] = str(program.parent)
    with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
        started = time.monotonic()
        process = subprocess.Popen(
            [str(program)],
            cwd=program.parent,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=output,
            stderr=errors,
            start_new_session=True,
        )
        is_late = threading.Event()

        def stop() -> None:
            is_late.set()
            os.killpg(process.pid, signal.SIGKILL)

        timer = threading.Timer(examples.TIMEOUT_SECONDS, stop)
        timer.start()
        try:
            _, status, usage = os.wait4(process.pid, 0)
        finally:
            timer.cancel()
        elapsed = time.monotonic() - started
        process.returncode = os.waitstatus_to_exitcode(status)
        if is_late.is_set():
            raise failed(f"{program.name} did not end after {examples.TIMEOUT_SECONDS} s")
        output.seek(0)
        errors.seek(0)
        texts = [file.read().decode("utf-8", "replace") for file in (output, errors)]
    numbers = {
        "user_cpu": usage.ru_utime,
        "system_cpu": usage.ru_stime,
        "elapsed": elapsed,
        # macOS says bytes, and Linux says KiB.
        "peak_rss": usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024),
    }
    return process.returncode, *texts, numbers


def measure_times(program: Path, expected: str) -> dict[str, float]:
    code, output, errors, numbers = launch(program)
    if code != 0:
        raise failed(f"{program.name} ended with {code}: {errors[:200]}")
    if output != expected:
        raise failed(f"{program.name} printed {output[:200]!r} instead of {expected!r}")
    if errors:
        raise failed(f"{program.name} wrote an error: {errors[:200]}")
    return numbers


def check_overflow(builder: Builder, is_direct: bool) -> dict[str, str]:
    """What an overflow does in both languages. A profile that says something else than
    its programs do would make the whole report wrong."""
    found = {}
    for side, program in builder.build(helper("overflow", is_direct)).items():
        code, output, errors, _ = launch(program)
        if code == 0 and output == "0\n":
            found[side] = "wraps"
        elif code != 0 and "overflow" in errors:
            found[side] = "stops"
        else:
            raise failed(f"{program.name} ended with {code}, printed {output!r} and said {errors[:200]!r}")
    expected = {"aic": "stops", "rust": "stops" if builder.profile["overflow_checks"] else "wraps"}
    if found != expected:
        raise failed(f"an overflow does {found}, and the profile says {expected}")
    return found


def is_reading(value: object) -> bool:
    """Whether the value can be a measured number. A report from a file can have anything."""
    is_number = isinstance(value, (int, float)) and not isinstance(value, bool)
    return is_number and 0 <= value <= sys.float_info.max


def ratio_of(value: float, base: float) -> float | None:
    """`value / base` when both are more than 0 and a number can say it. Only such a ratio
    has a logarithm. A short program can end before the clock of the processor has moved,
    so a time of 0 is no error, but it says nothing about a factor or a change."""
    if not (value and base):
        return None
    ratio = value / base
    return ratio if 0 < ratio <= sys.float_info.max else None


def spread_of(values: list[float]) -> float | None:
    """How far the middle half of the runs is apart. One run says nothing about it."""
    if len(values) < 2:
        return None
    low, middle, high = statistics.quantiles(values, n=4, method="inclusive")
    return (high - low) / middle if middle else 0.0


def paired(rounds: dict[str, dict[int, float]]) -> dict:
    """The median of the factors of each round. Both programs of a round ran one after the
    other, so a machine that gets slower changes it less than the factor of both medians."""
    aic, rust = (rounds[side] for side in SIDES)
    if aic.keys() != rust.keys():
        return {"unavailable": "a round has only one of both"}
    if zeros := sum(not (aic[number] and rust[number]) for number in aic):
        return {"unavailable": f"a value is 0 in {zeros} of {len(aic)} rounds"}
    ratios = [ratio_of(aic[number], rust[number]) for number in aic]
    if None in ratios:
        return {"unavailable": "a ratio is too large for a number"}
    spread = spread_of(ratios)
    entry = {"ratio": statistics.median(ratios), "low": min(ratios), "high": max(ratios)}
    return {**entry, "spread": spread, "noisy": (spread or 0) > NOISE_LIMIT}


def summary_of(runs: list[dict], name: str, statistic: str, missing: dict[str, str]) -> dict:
    """For each metric, both values with their factor, or the reason why there is none."""
    metrics = {}
    for metric in UNITS:
        rounds = {
            side: {
                run["round"]: run[metric]
                for run in runs
                if (run["case"], run["side"]) == (name, side) and not run["warmup"] and metric in run
            }
            for side in SIDES
        }
        values = {side: list(it.values()) for side, it in rounds.items()}
        if metric in missing or not all(values.values()):
            reason = "less than this script needs, so Linux does not say it" if metric == "peak_rss" else "no run"
            metrics[metric] = {"unavailable": missing.get(metric, reason)}
            continue
        entry = {side: STATISTICS[statistic](values[side]) for side in SIDES}
        entry["ratio"] = ratio_of(entry["aic"], entry["rust"])
        if entry["ratio"] is None and entry["aic"] and entry["rust"]:
            reason = f"the ratio of {entry['aic']} and {entry['rust']} is too large for a number"
            metrics[metric] = {"unavailable": reason}
            continue
        entry["spread"] = {side: spread_of(values[side]) for side in SIDES}
        entry["noisy"] = any((spread or 0) > NOISE_LIMIT for spread in entry["spread"].values())
        entry["paired"] = paired(rounds)
        metrics[metric] = entry
    return metrics


def averages_of(pairs: dict[str, dict]) -> dict:
    """The geometric mean of the factors, only over the whole set."""
    averages = {}
    without = [name for name, pair in pairs.items() if pair["status"] != "measured"]
    for metric in AVERAGED:
        if without:
            averages[metric] = {"unavailable": f"no numbers for {', '.join(without)}"}
            continue
        entries = {name: pair["metrics"][metric] for name, pair in pairs.items()}
        if no_ratio := [name for name, entry in entries.items() if not entry.get("ratio")]:
            reason = entries[no_ratio[0]].get("unavailable", "a value is 0")
            averages[metric] = {"unavailable": f"{', '.join(no_ratio)}: {reason}"}
            continue
        of_rounds = [entry["paired"].get("ratio") for entry in entries.values()]
        averages[metric] = {
            "ratio": geometric_mean([entry["ratio"] for entry in entries.values()]),
            "noisy": [name for name, entry in entries.items() if entry["noisy"]],
            "paired_ratio": None if None in of_rounds else geometric_mean(of_rounds),
            "paired_noisy": [name for name, entry in entries.items() if entry["paired"].get("noisy")],
        }
    return averages


def geometric_mean(ratios: list[float]) -> float:
    return math.exp(statistics.fmean(map(math.log, ratios)))


class Measurement:
    """Runs all programs of a set in turns."""

    def __init__(self, cases: list[Case], programs: dict[str, dict[str, Path]], rounds: int, warmups: int):
        self.cases, self.programs = cases, programs
        self.rounds, self.warmups = rounds, warmups
        self.runs: list[dict] = []
        self.errors: dict[str, str] = {}
        self.missing: dict[str, str] = {}

    def all_rounds(self, kind: str, rounds: int, warmups: int, measure) -> None:
        for number in range(warmups + rounds):
            sides = SIDES if number % 2 == 0 else SIDES[::-1]
            for case in self.cases:
                for side in sides:
                    if case.name in self.errors:
                        break
                    try:
                        program = self.programs[case.name][side]
                        numbers = measure(program, case.output)
                        for metric, value in numbers.items():
                            if not is_reading(value):
                                raise failed(f"{program.name}: {metric} is {value}")
                    except Result as result:
                        if result.status != "failed":
                            raise
                        self.errors[case.name] = str(result)
                        break
                    run = {"kind": kind, "round": number, "warmup": number < warmups}
                    self.runs.append({**run, "case": case.name, "side": side, **numbers})

    def times(self) -> None:
        self.all_rounds("times", self.rounds, self.warmups, measure_times)
        if sys.platform != "darwin":
            drop_inherited_peaks(self.runs, resource.getrusage(resource.RUSAGE_SELF).ru_maxrss * 1024)

    def counts(self) -> None:
        """Instructions and cycles, in runs of their own: the counter needs time too."""
        try:
            host = speed_gate.this_host()

            def measure(program: Path, expected: str) -> dict[str, int]:
                return speed_gate.run(host, program, expected, must_count=False, folder=program.parent)

            # Cachegrind gives the same count each time, and takes long.
            is_exact = host.most_rounds == 1
            rounds, warmups = (1, 0) if is_exact else (self.rounds, self.warmups)
            self.all_rounds("counts", rounds, warmups, measure)
            for metric in COUNTS:
                if metric not in host.metrics:
                    self.missing[metric] = f"{host.name} does not count them"
        except Result as result:
            self.missing.update(dict.fromkeys(COUNTS, str(result)))


def drop_inherited_peaks(runs: list[dict], own_peak: int) -> None:
    """Linux gives a new program the peak memory of the process that started it. So a number
    up to the peak of this script says nothing about the program."""
    unknown = {(run["case"], run["side"]) for run in runs if run["peak_rss"] <= own_peak}
    for run in runs:
        if (run["case"], run["side"]) in unknown:
            del run["peak_rss"]


def measure_set(options: argparse.Namespace, report: dict) -> None:
    manifest = read_manifest()
    names = list(entries_of(manifest, options.set))
    profile = {key: manifest["profiles"][options.profile][key] for key in ("opt_level", "overflow_checks")}
    if unknown := sorted(set(options.skip) - set(names)):
        raise failed(f"the set {options.set} has no {', '.join(unknown)}")
    cases = checked_cases_of(manifest, options.set)
    is_direct = all(case.is_direct for case in cases)
    report["set"] = {"name": options.set, "cases": names}
    report["profile"] = {"name": options.profile, **profile}
    report["method"] = {
        "order": ORDER,
        "warmups": options.warmups,
        "rounds": options.rounds,
        "statistic": options.statistic,
        "units": UNITS,
        "noise_limit": NOISE_LIMIT,
    }
    report["sources"] = {case.name: {"origin": case.origin, **case.fingerprints()} for case in cases}
    report["tools"]["rustc"] = gate_report.first_line("rustc", "--version")

    aic = examples.compiler(options)
    std = options.std.resolve()
    # With `--liyana`, the commit of the report is the one of this script, and not of the compiler.
    report["compiler_was_given"] = bool(options.aic)
    report["compiler"] = {
        "sha256": digest(Path(aic)),
        "std_sha256": digest(*liyana_names.sources(std)),
    }
    pairs: dict[str, dict] = {}
    report["pairs"] = pairs
    with tempfile.TemporaryDirectory(prefix="liyana-comparison.") as folder:
        builder = Builder(aic, std, profile, Path(folder).resolve())
        report["method"]["builds"] = builder.commands(is_direct)
        report["overflow"] = check_overflow(builder, is_direct)
        empty = helper("empty", is_direct)
        programs = {empty.name: builder.build(empty)}
        for case in cases:
            if case.name in options.skip:
                pairs[case.name] = {"status": "skipped", "reason": "left out with --skip"}
                continue
            try:
                programs[case.name] = builder.build(case)
            except Result as result:
                pairs[case.name] = {"status": "failed", "reason": str(result)}
        running = [case for case in (empty, *cases) if case.name in programs]
        measurement = Measurement(running, programs, options.rounds, options.warmups)
        report["load"] = [round(os.getloadavg()[0], 1)]
        measurement.times()
        measurement.counts()
        report["load"].append(round(os.getloadavg()[0], 1))
        sizes = {
            name: {side: program.stat().st_size for side, program in both.items()}
            for name, both in programs.items()
        }
    report["runs"] = measurement.runs
    if empty.name in measurement.errors:
        raise failed(measurement.errors[empty.name])

    def summary(name: str) -> dict:
        return summary_of(measurement.runs, name, options.statistic, measurement.missing)

    report["startup"] = summary(empty.name)
    for case in cases:
        if case.name in pairs:
            continue
        if reason := measurement.errors.get(case.name):
            pairs[case.name] = {"status": "failed", "reason": reason}
        else:
            pairs[case.name] = {
                "status": "measured",
                "file_bytes": sizes[case.name],
                # A run with another output has no numbers, and its pair is failed.
                "output": {
                    "expected": case.output,
                    "right_runs": sum(run["case"] == case.name for run in measurement.runs),
                },
                "metrics": summary(case.name),
            }
    report["averages"] = averages_of(pairs)


def shown(metric: str, value: float) -> str:
    unit = UNITS[metric]
    if unit == "seconds":
        return f"{value * 1000:.1f} ms"
    return f"{value / 1e6:.1f} MB" if unit == "bytes" else f"{value / 1e6:.1f} M"


def factor(entry: dict) -> str:
    if not entry.get("ratio"):
        return "-"
    return f"{entry['ratio']:.2f}" + ("~" if entry["noisy"] else "")


def print_report(report: dict) -> None:
    profile, method = report["profile"], report["method"]
    checks = "stops" if profile["overflow_checks"] else "wraps"
    print(
        f"rust-comparison: set {report['set']['name']}, profile {profile['name']}:"
        f" Rust with opt-level {profile['opt_level']}, an overflow {checks}; Liyana with --release,"
        f" an overflow stops"
    )
    print(f"  {method['statistic']} of {method['rounds']} rounds, load average {report['load']}")
    averages = report["averages"]

    def row(name: str, cells: list[str]) -> None:
        print(f"  {name:16}{''.join(f'{cell:>14}' for cell in cells)}")

    def table(title: str, prefix: str, entry_of) -> None:
        print(f"  Liyana / Rust, {title}, `~` is noisy:")
        row("", list(UNITS))
        for name, pair in report["pairs"].items():
            if metrics := pair.get("metrics"):
                row(name, [factor(entry_of(metrics[metric])) for metric in UNITS])
            else:
                print(f"  {name:16}{pair['status']}: {pair['reason']}")
        entries = [averages.get(metric, {}) for metric in UNITS]
        entries = [{key: it.get(prefix + key) for key in ("ratio", "noisy")} for it in entries]
        row("average", [factor(it) for it in entries])

    table("the median of the factors of the rounds", "paired_", lambda entry: entry.get("paired", {}))
    each = "medians" if method["statistic"] == "median" else "best values"
    table(f"the factor of both {each}", "", lambda entry: entry)
    reasons: dict[str, list[str]] = {}
    for metric, entry in averages.items():
        if "unavailable" in entry:
            reasons.setdefault(entry["unavailable"], []).append(metric)
    for reason, metrics in reasons.items():
        print(f"  no average of {', '.join(metrics)}: {reason}")
    startup = [
        f"{metric} {shown(metric, entry['aic'])} and {shown(metric, entry['rust'])}"
        for metric, entry in report["startup"].items()
        if "aic" in entry
    ]
    print(f"  An empty program, Liyana and Rust, not subtracted above: {'; '.join(startup)}")


def run(options: argparse.Namespace) -> int:
    output = options.output or RESULTS / f"{options.set}-{options.profile}.json"
    output.parent.mkdir(parents=True, exist_ok=True)
    # The report of an older run must not pass for one of this run.
    output.unlink(missing_ok=True)
    report = {**gate_report.about_this_run(), "format": FORMAT}
    try:
        report["machine"]["host"] = host_name()
        measure_set(options, report)
        states = {pair["status"] for pair in report["pairs"].values()}
        status = "failed" if "failed" in states else "incomplete" if "skipped" in states else "measured"
        bad = [
            f"{name}: {pair['reason']}"
            for name, pair in report["pairs"].items()
            if pair["status"] != "measured"
        ]
        reason = "; ".join(bad) or f"all {len(report['pairs'])} pairs"
        print_report(report)
    except Result as result:
        status, reason = "failed", str(result)
    report.update({"status": status, "reason": reason})
    output.write_text(json.dumps(report, indent=1) + "\n", encoding="utf-8")
    sys.stdout.flush()
    print(f"rust-comparison: {status.upper()}: {reason}", flush=True)
    return int(status == "failed")


def host_name() -> str:
    """The processor. `this_host` also asks for a counter, which can be missing."""
    try:
        return speed_gate.this_host().name
    except Result:
        return f"{sys.platform} {os.uname().machine}"


def read_report(file: Path) -> dict:
    try:
        report = json.loads(file.read_text(encoding="utf-8"))
        if report["format"] != FORMAT:
            raise failed(f"{file} is no report in the form {FORMAT}")
        if missing := {"revision", "compiler", "compiler_was_given", "load"} - report.keys():
            raise failed(f"{file} is no report: it has no {', '.join(sorted(missing))}")
    except (OSError, ValueError, KeyError, TypeError) as error:
        raise failed(f"{file} is no report: {error!r}") from error
    if report.get("status") not in ("measured", "incomplete"):
        raise failed(f"{file} has no complete result: {report.get('reason')}")
    return report


# For a value that a report does not have. It fits nothing, not even another missing one.
NOTHING = "nothing"


def value_at(report: dict, *path: str):
    for key in path:
        if not isinstance(report, dict) or key not in report:
            return NOTHING
        report = report[key]
    return report


def differences_between(before: dict, after: dict) -> list[str]:
    """Why the numbers of two reports do not belong together. Only the compiler of Liyana,
    its `std` and the commit may differ. The same output is no reason to compare: other
    programs can print the same."""
    reasons = []

    def same(what: str, *path: str) -> None:
        one, two = value_at(before, *path), value_at(after, *path)
        if one != two or one == NOTHING:
            reasons.append(f"{what}: {one} and {two}")

    same("set", "set", "name")
    if not reasons:
        same("programs of the set", "set", "cases")
    has_one_set = not reasons
    for key in ("name", "opt_level", "overflow_checks"):
        same(f"profile, {key}", "profile", key)
    for key in ("statistic", "rounds", "warmups", "order", "units", "noise_limit"):
        same(f"method, {key}", "method", key)
    for key in ("host", "system", "release", "processor"):
        same(f"machine, {key}", "machine", key)
    for tool in ("clang", "rustc", "valgrind"):
        same(tool, "tools", tool)
    for name in before["set"]["cases"] if has_one_set else ():
        found = {
            key: [value_at(report, "sources", name, key) for report in (before, after)]
            for key in ("aic", "rust", "crate")
        }
        if missing := [key for key, both in found.items() if NOTHING in both]:
            reasons.append(f"{name}: no fingerprint of its source ({', '.join(missing)})")
        elif changed := [key for key, (one, two) in found.items() if one != two]:
            reasons.append(f"{name}: another source ({', '.join(changed)})")
        if NOTHING in [value_at(report, "pairs", name, "status") for report in (before, after)]:
            reasons.append(f"{name}: no result")
    return reasons


def wrong_numbers_of(report: dict) -> list[str]:
    """The numbers of a report that no measurement gives. The times of a pair can be 0."""
    wrong = []
    for name, pair in report["pairs"].items():
        if pair["status"] != "measured":
            continue
        for metric in UNITS:
            entry = value_at(pair, "metrics", metric)
            if entry == NOTHING:
                wrong.append(f"{name}, {metric}: no entry")
                continue
            if "unavailable" in entry:
                continue
            values = {side: entry.get(side) for side in SIDES}
            spreads = {f"the spread of {side}": it for side, it in entry.get("spread", {}).items()}
            found = {**values, **{what: it for what, it in spreads.items() if it is not None}}
            bad = [f"{what} is {value}" for what, value in found.items() if not is_reading(value)]
            if not bad:
                expected, ratio = ratio_of(values["aic"], values["rust"]) or 0, entry.get("ratio")
                fits = is_reading(ratio) and math.isclose(ratio, expected, rel_tol=1e-9)
                if not fits and (expected or ratio is not None):
                    bad.append(f"the ratio is {ratio}, and the values give {expected or 'none'}")
            wrong += [f"{name}, {metric}: {reason}" for reason in bad]
    return wrong


def change_of(metric: str, before: dict, after: dict) -> dict:
    """How one metric of a pair changed, and what a reader must know about it."""
    for when, entry in (("before", before), ("after", after)):
        if "unavailable" in entry:
            return {"note": f"no number {when}: {entry['unavailable']}"}
    if not all(entry[side] for entry in (before, after) for side in SIDES):
        values = [" to ".join(shown(metric, entry[side]) for entry in (before, after)) for side in SIDES]
        return {"note": f"a value is 0: Liyana {values[0]}, Rust {values[1]}"}
    aic, rust = (ratio_of(after[side], before[side]) for side in SIDES)
    if aic is None or rust is None:
        return {"note": "the change is too large for a number"}
    noise = max((spread or 0) for entry in (before, after) for spread in entry["spread"].values())
    notes = []
    if before["noisy"] or after["noisy"]:
        notes.append("noisy")
    if abs(aic - 1) <= noise:
        notes.append("not more than the noise")
    if abs(rust - 1) > NOISE_LIMIT:
        # Its program and its compiler are the same.
        notes.append(f"Rust changed by {rust - 1:+.1%}, so the machine was different")
    return {"aic": aic, "rust": rust, "note": ", ".join(notes)}


def compare(options: argparse.Namespace) -> int:
    try:
        before, after = read_report(options.before), read_report(options.after)
        if reasons := differences_between(before, after):
            raise failed("the reports do not fit together:\n  " + "\n  ".join(reasons))
        reports = {"before": before, "after": after}
        if wrong := [f"{when}: {reason}" for when, it in reports.items() for reason in wrong_numbers_of(it)]:
            raise failed("a report has wrong numbers:\n  " + "\n  ".join(wrong))
    except Result as result:
        print(f"rust-comparison: NOT COMPARED: {result}", file=sys.stderr)
        return 1
    set_name, profile = after["set"]["name"], after["profile"]["name"]
    print(f"rust-comparison: set {set_name}, profile {profile}, {after['method']['statistic']}")
    for when, report in reports.items():
        revision = report["revision"]
        changed = " with changed files" if revision["changed_files"] else ""
        given = f", with another compiler ({report['compiler']['sha256'][:10]})" * report["compiler_was_given"]
        print(f"  {when}: commit {str(revision['commit'])[:10]}{changed}{given}, load average {report['load']}")
    if before["compiler"] == after["compiler"]:
        print("  Both have the same compiler and `std`, so each change is noise.")
    for metric in UNITS:
        print(f"  {metric}")
        logarithms, noisy = [], 0
        for name in after["set"]["cases"]:
            one, two = before["pairs"][name], after["pairs"][name]
            if off := [it for it in (one, two) if it["status"] != "measured"]:
                print(f"    {name:16} not compared, {off[0]['status']}: {off[0]['reason']}")
                logarithms.append(None)
                continue
            change = change_of(metric, one["metrics"][metric], two["metrics"][metric])
            if "aic" not in change:
                print(f"    {name:16} not compared, {change['note']}")
                logarithms.append(None)
                continue
            values = " to ".join(shown(metric, it["metrics"][metric]["aic"]) for it in (one, two))
            factors = " to ".join(factor(it["metrics"][metric]) for it in (one, two))
            note = f" ({change['note']})" if change["note"] else ""
            print(f"    {name:16} {values}, {change['aic'] - 1:+.1%}; times Rust {factors}{note}")
            logarithms.append(math.log(change["aic"]))
            noisy += bool(change["note"])
        if metric in AVERAGED:
            if None in logarithms:
                print("    average          none, a pair is missing")
            else:
                average = math.exp(statistics.fmean(logarithms)) - 1
                note = f" (with {noisy} of {len(logarithms)} changes that have a note)" if noisy else ""
                print(f"    average          {average:+.1%}{note}")
    return 0


NUMBER = re.compile(
    r"(?<!\w)(?<!\d\.)(?P<number>\d[\d_]*)(?=(?:[iu](?:8|16|32|64|size))?(?!\w))(?!\.\d)"
)


def with_number(source: str, old: int, new: int) -> tuple[str, int]:
    """The source with `new` in each place of `old`, and how many places it had."""
    places = 0

    def replaced(found: re.Match[str]) -> str:
        nonlocal places
        if int(found["number"].replace("_", "")) != old:
            return found[0]
        places += 1
        return str(new)

    return NUMBER.sub(replaced, source), places


def changed_case(case: Case, what: str, folder: Path) -> Case:
    """The pair with another amount of work, in a folder of its own."""
    old = case.work[what]
    new = case.changed.get(what, old + max(1, old // 10))
    texts = {}
    for file in (case.aic, case.rust):
        text = file.read_text(encoding="utf-8")
        for number, other in {old: new, **case.also.get(what, {})}.items():
            text, places = with_number(text, number, other)
            if not places:
                raise failed(f"{file.name} has no {number}, but the list says that it is its {what}")
        texts[file] = text
    aic, rust = folder / case.aic.name, folder / case.rust.name
    if not case.is_direct:
        crate = folder / "rust"
        (crate / "src/bin").mkdir(parents=True)
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copy2(case.crate / name, crate / name)
        rust = crate / "src/bin" / case.rust.name
    aic.write_text(texts[case.aic], encoding="utf-8")
    rust.write_text(texts[case.rust], encoding="utf-8")
    return replace(case, aic=aic, rust=rust, sha256=None)


def check_work(options: argparse.Namespace) -> int:
    """With each number of the work changed, both programs must print the same, and
    something else than before. So the output depends on this work in both."""
    manifest = read_manifest()
    cases = checked_cases_of(manifest, options.set)
    profile = manifest["profiles"][options.profile]
    aic, errors, checked = examples.compiler(options), [], 0
    for case in cases:
        for what in case.work:
            checked += 1
            with tempfile.TemporaryDirectory(prefix="liyana-comparison.") as scratch:
                # The folder of the crate gives its name to the target folder of cargo.
                folder = Path(scratch).resolve() / f"work-{case.crate.parent.name}"
                folder.mkdir()
                try:
                    builder = Builder(aic, options.std.resolve(), profile, folder)
                    both = builder.build(changed_case(case, what, folder))
                    outputs = {}
                    for side, program in both.items():
                        code, outputs[side], error, _ = launch(program)
                        if code != 0:
                            raise failed(f"{program.name} ended with {code}: {error[:200]}")
                    if outputs["aic"] != outputs["rust"]:
                        raise failed(f"Liyana printed {outputs['aic']!r}, and Rust {outputs['rust']!r}")
                    if outputs["aic"] == case.output:
                        raise failed("the output is the same as before")
                    print(f"  {case.name}, {what}: both follow the change", flush=True)
                except Result as result:
                    errors.append(f"{case.name}, {what}: {result}")
        for what in case.not_in_output:
            print(f"  {case.name}, {what}: not checked, the output does not show it", flush=True)
    for error in errors:
        print(f"  {error}", file=sys.stderr)
    print(f"rust-comparison: {checked - len(errors)} of {checked} amounts of work are checked by the output")
    return int(bool(errors))


def check_sources(_: argparse.Namespace) -> int:
    """The sources of an old comparison must stay as they were, or a new run says nothing about it."""
    manifest, checked, wrong = read_manifest(), 0, []
    for name in manifest["sets"]:
        cases = [case for case in cases_of(manifest, name) if case.sha256]
        checked += sum(len(case.sha256) for case in cases)
        wrong += [reason for case in cases for reason in case.wrong_sources(name)]
    for reason in wrong:
        print(f"  {reason}", file=sys.stderr)
    print(f"rust-comparison: {checked - len(wrong)} of {checked} sources that must not change are right")
    return int(bool(wrong))


def show_list(_: argparse.Namespace) -> int:
    manifest = read_manifest()
    for name, entry in manifest["sets"].items():
        print(f"set {name}: {entry['about']}\n  {', '.join(entries_of(manifest, name))}")
    for name, entry in manifest["profiles"].items():
        print(f"profile {name}: {entry['about']}")
    return 0


def positive(text: str) -> int:
    if (number := int(text)) < 1:
        raise argparse.ArgumentTypeError("must be at least 1")
    return number


def main() -> int:
    manifest = read_manifest()
    parser = argparse.ArgumentParser(description="Compares Liyana programs with the same ones in Rust.")
    commands = parser.add_subparsers(required=True)
    command = commands.add_parser("list", help="show the sets and the profiles")
    command.set_defaults(work=show_list)

    command = commands.add_parser("run", help="measure a set, and write a report")
    command.set_defaults(work=run)
    command.add_argument("--set", required=True, choices=manifest["sets"])
    command.add_argument("--profile", required=True, choices=manifest["profiles"])
    command.add_argument("--rounds", type=positive, default=11)
    command.add_argument("--warmups", type=int, choices=range(10), default=1)
    command.add_argument("--statistic", choices=STATISTICS, default="median")
    command.add_argument("--skip", action="append", default=[], metavar="NAME", help="leave out a pair")
    command.add_argument("--output", type=Path, help="the file of the report")

    check = commands.add_parser("check-work", help="check that the output of each pair follows its work")
    check.set_defaults(work=check_work)
    check.add_argument("--set", required=True, choices=manifest["sets"])
    check.add_argument("--profile", choices=manifest["profiles"], default="checked")
    sources = commands.add_parser("check-sources", help="check the sources that must not change")
    sources.set_defaults(work=check_sources)
    for command in (command, check):
        command.add_argument(
            "--liyana", "--aic", dest="aic", help="use this compiler instead of building one"
        )
        command.add_argument(
            "--std", type=Path, default=examples.ROOT / "std", help="the `std` of this compiler"
        )

    command = commands.add_parser("compare", help="compare two reports of one set and profile")
    command.set_defaults(work=compare)
    command.add_argument("before", type=Path)
    command.add_argument("after", type=Path)
    options = parser.parse_args()
    # Variables for Liyana programs can change what a program does.
    gate_report.set_environment()
    try:
        return options.work(options)
    except Result as result:
        print(f"rust-comparison: FAILED: {result}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
