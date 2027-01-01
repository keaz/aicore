"""Opt-in official Python MCP SDK interoperability check. No model, prompt or network."""
import asyncio
from contextlib import AsyncExitStack
from importlib.metadata import version
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from jsonschema import Draft202012Validator

from client import Coordinator
from mcp_client import ticket_file
from shop import git, shop, git_state, TEAM


async def checked(session, operation, **args):
    result = await asyncio.wait_for(session.call_tool("liyana_" + operation, args), timeout=115)
    output = result.structuredContent
    assert not result.isError and output["ok"], (operation, (output or {}).get("error", {}).get("kind"))
    return output


async def completed(session, request):
    deadline = asyncio.get_running_loop().time() + 90
    while asyncio.get_running_loop().time() < deadline:
        result = await checked(session, "publication", request=request)
        if result["state"] != "queued":
            return result
        await asyncio.sleep(.2)
    raise TimeoutError(request)


async def smoke():
    with TemporaryDirectory() as temp:
        parent = Path(temp).resolve()
        root = shop(parent / "project")
        git(root, "config", "user.name", "Shop")
        git(root, "config", "user.email", "shop@example.invalid")
        git(root, "config", "commit.gpgSign", "false")
        before = git_state(root)
        with Coordinator(root, managed=True, env={"GIT_CONFIG_GLOBAL": os.devnull,
                         "GIT_CONFIG_NOSYSTEM": "1", "GIT_TERMINAL_PROMPT": "0"}) as owner:
            async with AsyncExitStack() as sessions:
                clients = []
                details = []
                for role, mode in [("worker", "cli"), ("worker", "daemon"), ("integrator", "cli"),
                                   ("reviewer", "cli"), ("git", "cli")]:
                    member = owner.join(role=role, transport=mode)
                    ticket = ticket_file(parent, member)
                    params = StdioServerParameters(command=str(TEAM), args=["mcp", str(ticket)])
                    streams = await sessions.enter_async_context(stdio_client(params))
                    session = await sessions.enter_async_context(ClientSession(*streams))
                    initialized = await session.initialize()
                    catalog = await session.list_tools()
                    for tool in catalog.tools:
                        Draft202012Validator.check_schema(tool.inputSchema)
                        Draft202012Validator.check_schema(tool.outputSchema)
                    names = {tool.name for tool in catalog.tools}
                    for operation, expected in [("liyana_publish", "integrator"), ("liyana_approve", "reviewer"),
                                                ("liyana_git_approve", "reviewer"), ("liyana_commit", "git")]:
                        assert (operation in names) == (role == expected)
                    details.append([role, mode, initialized.protocolVersion, len(catalog.tools)])
                    clients.append(session)

                async def pair(session, name):
                    view = (await session.call_tool("liyana_view", {})).structuredContent
                    held = (await session.call_tool("liyana_reserve", {"selectors": [name], "delivery": "claim"}))
                    assert not held.isError, held
                    result = await session.call_tool("liyana_read", {"paths": ["src/math.liy"]})
                    assert "price" in result.structuredContent["contents"]["src/math.liy"]
                    return view["id"], view["revision"], held.structuredContent["session_id"]

                a, b = await asyncio.gather(pair(clients[0], "price"), pair(clients[1], "tax"))
                assert a[0] != b[0] and a[1] == b[1] and a[2] != b[2]
                denial = await clients[1].call_tool("liyana_reserve", {"selectors": ["price"], "delivery": "next"})
                assert denial.isError and denial.structuredContent["error"]["kind"] == "lock_ownership"
                writer, reviewer, actor = clients[2:]
                path = "src/math.liy"
                original = (root / path).read_text()
                first = original.replace("2 * units", "3 * units - 2")
                second = original.replace("    units\n", "    2 * units - 2\n")
                expected = first.replace("    units\n", "    2 * units - 2\n")

                async def prepare(client, content):
                    view = await checked(client, "view")
                    draft = await checked(client, "edit", tree=view["draft"]["tree"], path=path,
                                          content=content, delivery="edit")
                    item = await checked(client, "propose", tree=draft["draft"]["tree"], delivery="propose")
                    return item["proposal"]

                inputs = await asyncio.gather(prepare(clients[0], first), prepare(clients[1], second))
                job = await checked(writer, "validate", proposals=inputs, required=["cart_total"], delivery="checks")
                validation = await checked(writer, "wait", run=job["run"], timeout_ms=95000)
                assert validation["state"] == "passed"
                report = await checked(reviewer, "review", run=job["run"])
                assert report["tree"] == validation["tree"] and report["diff"][0]["after"]["content"] == expected
                permit = await checked(reviewer, "approve", run=job["run"], review=report["review"], delivery="permit")
                assert original == (root / path).read_text() and before == git_state(root)
                await checked(writer, "publish", request="files", approval=permit["approval"], delivery="publish")
                applied = await completed(writer, "files")
                assert applied["state"] == "published" and applied["tree"] == report["tree"]
                assert expected == (root / path).read_text() and before == git_state(root)
                options = dict(publication="files", subject="Shop changes")
                plan = await checked(actor, "git_review", **options)
                signoff = await checked(reviewer, "git_approve", **options, review=plan["review"], delivery="git")
                await checked(actor, "commit", request="commit", approval=signoff["approval"], delivery="commit")
                final = await completed(actor, "commit")
                assert final["state"] == "committed" and final["git_tree"] == plan["git_tree"]
                assert git(root, "rev-parse", "HEAD^{tree}").decode().strip() == plan["git_tree"]
                assert git(root, "rev-parse", "HEAD^").decode().strip() == before["head"]
                assert git(root, "show", ":notes") == b"base\nstaged\n"
                assert git(root, "show", "HEAD:" + path).decode() == expected
                after = git_state(root)
                assert all(before[k] == after[k] for k in ("worktrees", "branch", "notes", "untracked"))
                print(json.dumps(dict(sdk=version("mcp"), clients=details, independent=True, conflict="lock_ownership",
                                      test="cart_total", approved=applied["tree"], commit_tree=final["git_tree"])))


if __name__ == "__main__":
    asyncio.run(smoke())
