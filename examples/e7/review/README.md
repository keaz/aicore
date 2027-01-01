# A change and its review

`base/` and `candidate/` are two versions of a small project. The tests of the candidate pass. Still, the change has three problems:

- `Lost` is a new kind of delivery, and `_ => 0` in `discount` takes it.
- `discount` does not promise any more that its result is at most 100.
- `test_with_discount` has one assertion fewer.

Make a repository from the first version, put the second one over it, and ask for a review:

```bash
cp -R examples/e7/review/base /tmp/parcels
cd /tmp/parcels
git init
git add --all
git commit --message "Version 0.1.0"
cp -R <this folder>/candidate/. .
liyana review --base HEAD
```

`review.txt` has the answer without the names of the commits and without the ids. The exit code is 1. [The guide](../../../docs/agent-tooling/commands/liyana-review.md) explains the reasons.
