"""Opt-in official Python MCP SDK interoperability check. No model, prompt or network."""
import asyncio
from contextlib import AsyncExitStack
from importlib.metadata import version
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from jsonschema import Draft202012Validator

from client import Coordinator
from mcp_client import ticket_file
from shop import shop, git_state, TEAM


async def smoke():
    with TemporaryDirectory() as temp:
        parent = Path(temp).resolve()
        root = shop(parent / "project")
        before = git_state(root)
        with Coordinator(root, managed=True) as owner:
            async with AsyncExitStack() as sessions:
                clients = []
                details = []
                for mode in ["cli", "daemon"]:
                    member = owner.join(transport=mode)
                    ticket = ticket_file(parent, member)
                    params = StdioServerParameters(command=str(TEAM), args=["mcp", str(ticket)])
                    streams = await sessions.enter_async_context(stdio_client(params))
                    session = await sessions.enter_async_context(ClientSession(*streams))
                    initialized = await session.initialize()
                    catalog = await session.list_tools()
                    for tool in catalog.tools:
                        Draft202012Validator.check_schema(tool.inputSchema)
                        Draft202012Validator.check_schema(tool.outputSchema)
                    details.append([mode, initialized.protocolVersion, len(catalog.tools)])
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
                print(json.dumps(dict(sdk=version("mcp"), clients=details, independent=True, conflict="lock_ownership")))
        assert before == git_state(root)


if __name__ == "__main__":
    asyncio.run(smoke())
