# Roadmap

*For users of Liyana and for contributors.*

This page says what comes next. It has no dates: a version comes when its work is done. The [status matrix](../README.md#status) says what works today.

## The next release: 0.2.0

- Everything that is finished on `main`. The folder [changes](../changes/README.md) has the list, and what breaks older programs.
- Faster programs: enums that need less memory, a faster runtime for texts, lists and JSON.
- More proofs: `liyana check --show-checks` lists [the places that can stop a program](reference/contracts.md#the-places-that-can-stop-a-program). A package can demand that there are none ([setting](reference/contracts.md#a-package-that-cannot-stop-by-mistake)), and `liyana check --trust` names [what a program believes without a proof](reference/contracts.md#what-a-program-believes-without-a-proof) ([design](prod-readiness/compile-time-proofs-proposal.md)). No version waits for this.

## Before version 1.0

- Programs that are nearly as fast as the same ones in Rust ([plan and measurements](prod-readiness/rust-speed-plan.md)).
- Long tests of the memory in each night, seven of them in a row without a fault ([#591](https://github.com/keaz/aicore/issues/591)).
- Packages that are easy to find and to change ([#606](https://github.com/keaz/aicore/issues/606)).
- From 1.0 on, an update of `liyana` breaks no program ([language versions](adr/0005-language-versions.md)). Until then, a new version can.

## A compiler that is written in Liyana

The Rust compiler is ported to Liyana part by part ([decision](selfhost/port-decision.md), [plan](selfhost/port-plan.md)). No version waits for this.

- **Done:** the tools that compare both compilers, the features of the language that a compiler needs, and the lexer and the parser ([#659](https://github.com/keaz/aicore/issues/659)). They are fast enough, so the port goes on ([result](selfhost/s1-result.md)).
- **After version 1.0:** all other parts.

## After version 1.0

- WebAssembly modules with texts and lists that run in a browser.

## Not planned

- Libraries in the compiler or in `std`: web frameworks, database clients and similar parts are [packages](prod-readiness/service-and-p2p-capability-boundary.md#the-rule).
- Windows, for now. The [support policy](release/lts-policy.md#supported-systems) names the systems.
- A server for packages, for now. Packages come from [git repositories](package-workflow.md).

## Take part

[These issues are free](https://github.com/keaz/aicore/issues?q=is%3Aissue%20state%3Aopen%20label%3A%22help%20wanted%22), [these are good for a start](https://github.com/keaz/aicore/issues?q=is%3Aissue%20state%3Aopen%20label%3A%22good%20first%20issue%22), and [CONTRIBUTING.md](../CONTRIBUTING.md#take-an-issue) says how you take one. Bug reports, documents, examples and packages are welcome at any time. The [detailed plan](prod-readiness/execution-plan.md) has the order of all the work.
