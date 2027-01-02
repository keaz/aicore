# Liyana skills for Codex and Claude Code

Use [liyana-coding](liyana-coding/SKILL.md) to write and test a Liyana package.
If several agents share a checkout, start with
[liyana-multi-agent](liyana-multi-agent/SKILL.md) and use the coding guidance
inside each assigned draft.

| Skill | When to use it |
| --- | --- |
| [liyana-coding](liyana-coding/SKILL.md) | Create a package, navigate callers, write a module and run its tests. |
| [liyana-multi-agent](liyana-multi-agent/SKILL.md) | Reserve work, edit private drafts over MCP, review a combined result and recover interrupted requests. |
| [liyana-best-practices](liyana-best-practices/SKILL.md) | Review an API change or diagnose a failing check, build or test. |
| [liyana-design-by-contract](liyana-design-by-contract/SKILL.md) | Specify preconditions, postconditions and invariants and test their boundaries. |
| [liyana-effect-discipline](liyana-effect-discipline/SKILL.md) | Trace effects, capabilities and resource ownership through callers. |
| [liyana-dry-principle](liyana-dry-principle/SKILL.md) | Share one validation rule while preserving differences between callers. |
| [liyana-kiss-principle](liyana-kiss-principle/SKILL.md) | Simplify control flow while preserving behavior. |
| [liyana-performance-best-practices](liyana-performance-best-practices/SKILL.md) | Compare runtime, copying and memory costs on the same workload. |

## Install in ordinary sessions

Copy each desired `liyana-*` directory intact, including `SKILL.md`,
`agents/` and any `references/`. The six former `aicore-*` topics now use
the `liyana-` prefix. Preserve any local customizations when upgrading.

- For [Codex](https://learn.chatgpt.com/docs/build-skills), use the skill installer
  with the repository path, for example `skills/liyana-coding`. Its default
  personal destination is `~/.codex/skills/`. Use `.agents/skills/` for a
  project installation.
- For [Claude Code](https://code.claude.com/docs/en/skills), copy the directories
  into `~/.claude/skills/` for personal use or `.claude/skills/` for one project.

In a fresh session, try `Use $liyana-coding to add quantity validation and tests`
in Codex or `/liyana-coding Add quantity validation and tests` in Claude Code.
Use `$liyana-multi-agent` or `/liyana-multi-agent` to plan the handoff between
two workers. The [shop exercise](liyana-multi-agent/references/shop.md) shows
one file, two independent proposals and one combined test.

## Work in a shared checkout

Installing these instructions does not start a server, grant a role or isolate
a client. Follow the [operator guide](../docs/agent-tooling/managed-checkout-setup.md)
to prepare one managed host. Give every participant a separate connection.
Use the [review procedure](liyana-multi-agent/references/coordination.md) to
keep publication and Git decisions separate.

Supervised clients have private homes and restricted settings. Supply the
relevant instructions through the trusted controller. Keep skill directories
and personal client settings out of managed drafts. If the connection,
isolation or role check fails, stop before editing the shared project.
