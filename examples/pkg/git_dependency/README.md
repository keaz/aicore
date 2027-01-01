# A package from a git repository

`app` uses the package `greeting` from a git repository:

```toml
greeting = { git = "../greeting", tag = "v0.1.0" }
```

An address on a server works in the same way, for example `https://github.com/example/greeting`. This example has the folder `greeting` instead, so it needs no network.

A folder of this repository cannot be a git repository of its own. So copy the example and make one:

```bash
cp -R examples/pkg/git_dependency /tmp/git_dependency
cd /tmp/git_dependency/greeting
git init && git add --all && git commit --message "Version 0.1.0" && git tag v0.1.0
cd ../app
liyana lock
liyana run
```

`liyana lock` writes the commit of the tag and a checksum of the files into `liyana.lock`. From then on, `liyana run --offline` works too, because the package is in the cache.

`scripts/ci/examples.sh` runs these commands.
