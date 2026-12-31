# Contributing to AICore

Thank you for your interest. This page says which help is useful now, and how your change gets into the project.

## What is welcome now

AICore is not at version 1.0 yet, and one person maintains it.

| | Before version 1.0 |
|---|---|
| Bug reports | Welcome, also for the setup and for error messages that do not help |
| Packages | Welcome: changes of our packages, and packages of your own |
| Documentation and examples | Welcome, also comments and examples in the files of `std/` |
| Changes of the compiler, the C runtime and the functions of `std` | Please wait until version 1.0. These parts change many times each day, and your branch would have conflicts at once. Write a bug report instead |

A library belongs in a package, and not in the compiler or `std`. [The rule](docs/prod-readiness/service-and-p2p-capability-boundary.md#the-rule) says where the border is.

## Report a bug

[Fill in the form](https://github.com/keaz/aicore/issues/new/choose) with:

- a small program, and the command that you ran
- what happened, and what you expected
- the output of `liyana --version` and `clang --version`, and your operating system

For a security problem, please use the private form in [SECURITY.md](SECURITY.md).

## Work on a package

A package is small, and you can check all of it in seconds. These are ours: [args](https://github.com/keaz/aicore-args), [config](https://github.com/keaz/aicore-config), [http](https://github.com/keaz/aicore-http), [log](https://github.com/keaz/aicore-log), [pool](https://github.com/keaz/aicore-pool), [retry](https://github.com/keaz/aicore-retry) and [routing](https://github.com/keaz/aicore-routing).

Install the tools of the [setup guide](docs/local-machine-setup.md#1-prerequisites). Then build the compiler, and check a package with it:

```bash
git clone https://github.com/keaz/aicore.git
git clone https://github.com/keaz/aicore-args.git
cd aicore
cargo build
cd ../aicore-args
AIC=../aicore/target/debug/liyana ./ci.sh
```

The first `cargo build` takes some minutes. If a check stops with `E2127` after you built a newer compiler, run `../aicore/target/debug/liyana setup` once: it installs the `std` of this compiler.

For a package of your own, start with the [package workflow](docs/package-workflow.md). It lives in your repository, and you need no permission from us.

## Work on documentation and examples

Run the smallest check for your change, in the folder of this repository:

| You change | Check |
|---|---|
| A page in `docs/` | `LIYANA_DOC_TEST_FILTER=docs/tutorial cargo test --locked --test doc_code_blocks_tests`, with the path of your page |
| A comment in `std/` | `cargo test --locked --test std_doc_examples_tests` and `make std-doc-check` |
| An example | `cargo run -- run <file>` |

The first of these tests builds for some minutes and needs about 8 GB of memory. After that, it takes seconds. You do not need `make init` or `make ci`: they are for the maintainer, and GitHub runs the full checks for your pull request.

The repository has a list of all AICore programs of its documents, examples and tests, in `tests/port/`. When you add or change one, GitHub shows a failed check "Corpus of the port" with the command that updates the list. Run it and commit `tests/port/`, or write in the pull request that you cannot run it, and the maintainer does it.

[The detailed guide](docs/contributing.md) explains the tests and the rules for code in documents, and [the architecture](docs/architecture.md) shows where each part of the compiler is.

## Take an issue

The labels of an issue say who can take it:

| Label | Meaning |
|---|---|
| `help wanted` | [Free](https://github.com/keaz/aicore/issues?q=is%3Aissue%20state%3Aopen%20label%3A%22help%20wanted%22): you can take it. [`good first issue`](https://github.com/keaz/aicore/issues?q=is%3Aissue%20state%3Aopen%20label%3A%22good%20first%20issue%22) marks the easy ones |
| `in-progress`, or a person is assigned | Somebody works on it |
| `epic` | A list of other issues |
| None of these | For the maintainer. Ask in the issue before you start |

- To take a free issue, write a comment that you want to do it. That is enough. The maintainer then assigns it to you.
- An issue without news for 14 days is free again. A short comment, such as "I still work on it", is news.
- If you stop, say so in the issue. This is no problem.

The [roadmap](docs/roadmap.md) says what comes next.

## Send your change

1. [Take an issue](#take-an-issue), or open one, and write there that you want to do it. For a wrong word or a broken link, you need no issue.
2. Fork the repository, and make a branch from the newest `main`. A change of a package goes to the repository of the package.
3. Make one change for one purpose, and run the check for it. When a user sees the change, add [a file with one line](changes/README.md) for the change log.
4. Open a pull request against `main`. Say what changes and why, and which checks you ran.
5. If this is your first pull request here, GitHub waits for the maintainer before it runs the checks. They need about 40 minutes, and the one that counts is `CI Status Summary`.

The maintainer reviews each pull request, usually within a week, but this is not promised. Your pull request goes before the maintainer's own work: `main` gets that work [in groups](docs/contributing.md#how-changes-reach-main), about once or twice a day. If a check fails in a part that you did not touch, say so in the pull request. You do not have to repair it. If your branch gets a conflict with work of the maintainer, the maintainer solves it. [This table](docs/contributing.md#when-main-is-red) says what a red check means.

## Code written with AI

Code and text written with AI are welcome. You are responsible for your change, as if you wrote it by hand:

- You tested it.
- You can explain it, and you answer the questions of the review.

[AGENTS.md](AGENTS.md) has rules for AI agents that work for the maintainer. For your change, this page comes first: your agent does not need `make ci`, and it does not close issues.

## License

Your contribution gets the two licenses of the project, MIT and Apache 2.0. [COPYRIGHT.md](COPYRIGHT.md#contributions) has the exact text.

## Questions

Ask in the [discussions](https://github.com/keaz/aicore/discussions/categories/q-a). The [code of conduct](CODE_OF_CONDUCT.md) counts there, and everywhere else in the project.
