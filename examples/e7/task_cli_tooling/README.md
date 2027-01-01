# Task CLI Tooling Demo

This project is a small Liyana CLI application that stores tasks in a newline-delimited text file.

Commands:
- `help`
- `list`
- `stats`
- `add <title>`
- `done <id>`

Environment:
- `LIYANA_TASK_CLI_FILE` overrides the storage file path.

Feature workflow against this project:

```bash
liyana query --project examples/e7/task_cli_tooling --kind function --name 'validate*' --has-contract --json
liyana symbols --project examples/e7/task_cli_tooling --json
liyana context --project examples/e7/task_cli_tooling --for function mark_done --depth 2 --limit 5 --json
liyana scaffold struct Task --field id:Int --field done:Bool --field title:String --with-invariant 'id >= 0'
liyana synthesize --from spec validate_task_index --project examples/e7/task_cli_tooling --json
liyana testgen --strategy boundary --for function validate_task_index --project examples/e7/task_cli_tooling --emit-dir tests/generated --json
liyana checkpoint create --project examples/e7/task_cli_tooling --json
liyana patch --preview examples/e7/task_cli_tooling/patches/add_storage_hint.json --project examples/e7/task_cli_tooling --json
```

Example run:

```bash
LIYANA_TASK_CLI_FILE=/tmp/task-cli.txt liyana run examples/e7/task_cli_tooling -- add "write release notes"
LIYANA_TASK_CLI_FILE=/tmp/task-cli.txt liyana run examples/e7/task_cli_tooling -- list
LIYANA_TASK_CLI_FILE=/tmp/task-cli.txt liyana run examples/e7/task_cli_tooling -- done 0
LIYANA_TASK_CLI_FILE=/tmp/task-cli.txt liyana run examples/e7/task_cli_tooling -- stats
```
