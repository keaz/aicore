"""The names of the files and settings of Liyana, for all scripts of this repository.

Each one also has its name from before the language was called Liyana: `.aic`, `aic.toml`,
`AIC_STD_ROOT`. The scripts read both, because they also work on older commits and packages.
`docs/compatibility-migration-policy.md` says how long the compiler does.
"""

from __future__ import annotations

import os
import re
from collections.abc import Mapping
from pathlib import Path, PurePosixPath

# In each of these, the present name is the first one.
ENDINGS = (".liy", ".aic")
MANIFEST = ("liyana.toml", "aic.toml")
WORKSPACE = ("liyana.workspace.toml", "aic.workspace.toml")
LOCKFILE = ("liyana.lock", "aic.lock")
SETTINGS = ("LIYANA_", "AIC_")


class Unclear(SystemExit):
    """A search for sources that found nothing, or one source two times."""


# ---- Files ----


def is_source(path: str | PurePosixPath | Path) -> bool:
    # macOS writes files such as `._main.liy` on a drive with exFAT.
    path = PurePosixPath(path)
    return path.suffix in ENDINGS and not path.name.startswith(".")


def sources(folder: Path, pattern: str = "**/*", *, can_be_empty: bool = False) -> list[Path]:
    """The sources in `folder` in the order of their paths.

    A gate that checks nothing passes, so a folder without a source is an error. So is a source
    with both endings: each check would count it two times.
    """
    found = sorted(path for path in folder.glob(pattern) if is_source(path) and path.is_file())
    if not found and not can_be_empty:
        raise Unclear(f"there is no source in {folder}")
    twice = sorted(path for path in found if path.suffix == ENDINGS[1] and same(path) != path)
    if twice:
        names = ", ".join(f"{path} and {same(path).name}" for path in twice)
        raise Unclear(f"these sources are there with both endings: {names}")
    return found


def same(path: Path) -> Path:
    """The file at `path`, or the one that has its name with the present ending."""
    new = path.with_suffix(ENDINGS[0])
    return new if path.suffix == ENDINGS[1] and new.is_file() else path


def file_of(folder: Path, names: tuple[str, str]) -> Path | None:
    """The project file of `folder` with one of these names, such as `MANIFEST`."""
    found = [folder / name for name in names if (folder / name).is_file()]
    if len(found) > 1:
        raise Unclear(f"{folder} has both {' and '.join(names)}")
    return found[0] if found else None


def main_of(project: Path) -> Path:
    """The file that the project starts with: the `main` of its manifest, or `src/main`."""
    manifest = file_of(project, MANIFEST)
    text = manifest.read_text(encoding="utf-8") if manifest else ""
    package = re.split(r"^\s*\[", text.partition("[package]")[2], maxsplit=1, flags=re.MULTILINE)[0]
    if main := re.search(r'^\s*main\s*=\s*"([^"]+)"', package, re.MULTILINE):
        return project / main[1]
    return same(project / f"src/main{ENDINGS[1]}")


def name_here(root: Path, name: str) -> str:
    """The name that a file of an older commit has in the checkout at `root`."""
    return same(root / name).relative_to(root).as_posix()


def name_in_fingerprint(path: Path) -> str:
    """The name of a file for the fingerprint of a measurement: a source has the ending from
    before, so a new ending alone does not make another program of it."""
    return path.with_suffix(ENDINGS[1]).name if path.suffix == ENDINGS[0] else path.name


# ---- Settings ----


def setting(name: str, default: str | None = None) -> str | None:
    """The value of the setting, `STD_ROOT`. The present name counts, also when it is empty."""
    for prefix in SETTINGS:
        if (value := os.environ.get(prefix + name)) is not None:
            return value
    return default


def set_default(name: str, value: str) -> None:
    """Gives the setting a value when the user did not."""
    if setting(name) is None:
        os.environ[SETTINGS[0] + name] = value


def for_any_compiler(settings: Mapping[str, str]) -> dict[str, str]:
    """The settings with both of their names, for a compiler that can be an older one."""
    return {prefix + name: value for name, value in settings.items() for prefix in SETTINGS}


def is_setting(name: str) -> bool:
    return name.startswith(SETTINGS)
