# Security Policy

## Report a security problem

Please do not open a public issue, pull request or discussion for a security problem.

Report it in private on GitHub:

1. Open [the form for a private report](https://github.com/keaz/aicore/security/advisories/new). You find it also in the tab **Security** of the repository, with the button **Report a vulnerability**.
2. Describe the problem. Only the maintainers and you can read the report.

You need a GitHub account for this. An email address is not necessary.

A good report has:

- the version or the commit (`liyana --version`), the operating system and the version of `clang`
- a small program or a list of commands that shows the problem
- what an attacker can do with it

## What happens then

- The maintainers answer in the private report and ask when something is not clear.
- When the problem is confirmed, the correction goes into `main` and into the next release.
- After that, the report is published as a security advisory, with your name if you want that.

Liyana is a small project before version 1.0. So this page promises no number of days. If you want to publish your findings at a certain date, write it in the report.

## Which versions get corrections

Only the newest version. The [support policy](docs/release/lts-policy.md) has the details.

## What is a security problem

- A program that passes `liyana check` and reads or writes memory that it does not own, without `unsafe` code or an `extern` function
- A function of `std` that is less safe than its document says, for example a certificate that a TLS client must refuse, or random numbers that an attacker can guess
- A package that starts a command or changes files outside of the project when `liyana` installs, checks or builds it
- A program in `liyana run --sandbox` that does something that its profile forbids, without an `extern` function
- A download of a release that is not what this repository built

These are normal bugs, and a public [issue](https://github.com/keaz/aicore/issues) is right for them:

- a wrong result, a crash of the compiler, or an error message that does not help
- a panic in a program, because a panic is the defined end for an error such as an overflow

`liyana run` and `liyana test` start the program with your rights. Start only programs that you trust, or use a virtual machine.

The [threat model](docs/security-threat-model.md) says what the project protects and how.
