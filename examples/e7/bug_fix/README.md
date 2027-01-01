# Does the new test find the defect?

`base/` is a calculator that does not know `*`: `_ => 0` in `eval` takes `Mul`, and the compiler has nothing to say about it. `candidate/` repairs that and has two new tests. Both pass.

- `test_mul` fails on the base, so it shows the defect.
- `test_mul_with_zero` passes on the base too. Alone, it would not have found anything.

Make a repository from the first version, put the second one over it, and ask for the review of a bug fix:

```bash
cp -R examples/e7/bug_fix/base /tmp/calculator
cd /tmp/calculator
git init
git add --all
git commit --message "Version 0.1.0"
cp -R <this folder>/candidate/. .
liyana review --base HEAD --bug-fix
```

`review.txt` has the answer without the names of the commits and without the ids. The exit code is 1, because a person has to say that the second test is only an extra. [The guide](../../../docs/agent-tooling/commands/liyana-review.md#a-bug-fix) explains the reasons.
