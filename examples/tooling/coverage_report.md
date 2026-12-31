# Coverage Report Example

Run the tests of a package and report the functions that they call:

```bash
liyana coverage examples/e7/agent_commands --report target/tooling/coverage.json
```

Gate with a minimum threshold:

```bash
liyana coverage examples/e7/agent_commands --check --min 40 --report target/tooling/coverage-check.json
```

`coverage_pct` counts functions, not lines. A function with `"covered": false` is one that no test
calls:

```json
{
  "phase": "coverage",
  "schema_version": "2.0",
  "input": "examples/e7/agent_commands",
  "tests": {
    "root": "examples/e7/agent_commands",
    "total": 2,
    "passed": 2,
    "failed": []
  },
  "summary": {
    "files_total": 2,
    "functions_total": 5,
    "functions_covered": 2,
    "coverage_pct": 40.0
  },
  "check": {
    "min_pct": 40.0,
    "passed": true
  },
  "files": [
    {
      "path": "examples/e7/agent_commands/src/users.aic",
      "functions_total": 3,
      "functions_covered": 2,
      "functions": [
        { "name": "adult", "line": 7, "covered": true },
        { "name": "older", "line": 11, "covered": true },
        { "name": "child", "line": 16, "covered": false }
      ]
    }
  ]
}
```

The example leaves out the entry of `src/main.aic`.
