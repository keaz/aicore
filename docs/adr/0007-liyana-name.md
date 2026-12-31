# ADR 0007: The name Liyana, and how the old names go away

*For contributors to the compiler, and for authors of packages.*

- Status: accepted (2026-12-31). The work is the epic [#768].
- Date: 2026-12-31
- Applies to: the language, the command line tool, the ending of source files, project files, settings, downloads and the editor
- Issue: LIY-T01 ([#769])

## Summary

The language is **Liyana**, the command is **`liyana`**, and a source file ends in **`.liy`**. Version 0.3.0 brings the
new names. It reads all old names too, and they work until version 1.0. `liyana migrate` moves a project. The meaning of
a program does not change.

The table of the names and the rules for a user are in the
[compatibility policy](../compatibility-migration-policy.md#the-rename-to-liyana). This page has the reasons.

## Context

The names `AICore`, `aic` and `.aic` are in many places: 1,000 source files, 68 manifests, 9 packages in repositories of
their own, the settings of users, an editor extension, and answers in JSON that other programs read. The
[baseline](../maintainer/liyana-baseline.md) has the numbers. A change of all of them at one moment would stop each
project until its last package has moved.

## Decisions

1. **One tool reads both, and writes the new names.** `liyana` reads `.aic` and `.liy`, `aic.toml` and `liyana.toml`. So
   a project and its packages can move one after the other, in each order.
2. **`aic` stays as a second name of the command until version 1.0.** It does the same, and says on standard error that
   the name is `liyana` now. Standard output and the exit code are the same, so a script and an agent go on.
3. **Two files for one thing are an error.** `math.aic` next to `math.liy`, or `aic.toml` next to `liyana.toml`, is
   nearly always a move that stopped in the middle. The tool names both files and takes neither of them. An order of
   precedence would hide an old copy that somebody still edits.
4. **For settings, the new name wins.** A script that has to work with old and new versions sets `AIC_HOME` and
   `LIYANA_HOME`. That is no mistake, so it is no error.
5. **A project keeps its generation until somebody moves it.** With `aic.toml`, `liyana lock` writes `aic.lock`. So
   people with an older version can work in the same project. Only `liyana migrate` moves it.
6. **Names that only programs read stay.** This holds for the protocol `aic-compiler-json`, the addresses of the
   schemas, `aicore_memory_counts`, the name of the tool in SARIF, and the source of a diagnostic in an editor. A change
   would break clients and give nothing to anybody. In SARIF, it would also open each alert again as a new one.
7. **Names inside of a program stay.** This holds for the functions `aic_rt_*`, the macros and types of the C runtime,
   and the names of intrinsics. They are no public interface, and they never appear in a source of a user.
8. **The repository stays `keaz/aicore`, and the extension stays `keaz.aic-language-tools`.** The signature of a release
   names the repository and its workflow, and the Marketplace updates an extension only under its identifier. A new name
   of the repository is a separate step of the maintainer. Then this page and `docs/release/verify-download.md` change.
9. **The compiler in its own language is `liyanac`, in `compiler/liyanac/`.** It is not released, so it gets no old name.
10. **The Rust crate is `liyana`.** It is not published. On crates.io, `aicore` belongs to another project.
11. **The rename comes with a minor version.** Version 0.2.0 is prepared without it, so it is 0.3.0. A patch version
    has no part of it.

## Other ways

| Way | Why not |
|---|---|
| All at once, without old names | Each package has to move before the first program builds again. Older versions of packages never build again. |
| Old names for one minor version | Nine other repositories have to move, and all agents learned the old names. The code that reads two endings is small, so the time costs little. |
| Keep `aic.toml` and `AIC_*` | Less work, but each new project has the old name in it forever, or needs a second rename later. |
| Keep the old name in new projects until 1.0 | Most projects start after now, so each of them would have to move. |
| `.liy` before `.aic`, without an error | An old copy of a module stays in the folder, and nobody sees that edits have no effect. |

## Consequences

- Each place that looks for a source file has to know two endings. So there is one place in the compiler that knows
  them ([#771]), and scripts have one too ([#777]).
- A tool that finds no file is a danger: a gate without inputs passes. `scripts/release/rename_baseline.py compare`
  finds a source that is gone.
- After 1.0, only `liyana migrate` reads the old names. All other commands name it in their error.

[#768]: https://github.com/keaz/aicore/issues/768
[#769]: https://github.com/keaz/aicore/issues/769
[#771]: https://github.com/keaz/aicore/issues/771
[#777]: https://github.com/keaz/aicore/issues/777
