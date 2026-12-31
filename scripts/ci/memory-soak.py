#!/usr/bin/env python3
"""Soak test: a server written in Liyana answers many HTTP requests, and its
memory must not grow.

    memory-soak.py                        the small run of `make ci`
    memory-soak.py --requests 1000000     the run of the production gate

`benchmarks/memory/soak_server.aic` takes orders as JSON, keeps maps behind
locks, starts tasks for its reports and sends their results through channels.
The clients of this script check every answer. They also send requests that the
server must refuse, close connections in the middle of a request, and send
requests whose handler panics, because such paths are the first ones to forget a
value. After a panic the client gets a 500, and the locks that the handler held
must be free again and have their old values.

Two builds of the server get the same requests:

- The normal build with `--release`. After each tenth of the requests, all
  clients wait and the script reads how much memory the process has. The last
  value may be at most `--limit` percent above the first one. When it is higher,
  the same server gets the same number of requests again, and its memory may not
  grow by so much a second time. A leak grows with the requests, so it fails both
  times. A single step of some pages, which macOS shows on a busy computer, does
  not come again.
- The same with `--check-leaks`. At its end the runtime reports each block that
  is not released and each handle that is still open, and there must be none.

On macOS the memory is the "physical footprint", which includes what the system
has compressed. On Linux it is the resident and the swapped memory. The resident
memory alone gets smaller when other programs need memory, which would hide a
leak.

`ALLOCATOR` tells the allocator of the system to keep no free memory for each
processor or thread. Otherwise the server, which needs less than 3 MiB, grows by
some pages of 16 KiB each time its threads meet on other processors, although it
has the same number of live blocks after 200,000 and after 4,000,000 requests.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import ctypes
import errno
import json
import os
import re
import signal
import socket
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable
from pathlib import Path

import example_programs as examples

SERVER = examples.ROOT / "benchmarks/memory/soak_server.aic"
SMALL_RUN = 100_000
TENTHS = 10
CLIENTS = 4
CUSTOMERS = 50  # of each client
REQUESTS_PER_CONNECTION = 50
# macOS has 16,384 ports for clients, and frees the port of a connection that the
# client closed after 30 seconds. A run must leave ports for other programs, so the
# clients of a large run close at most about this many connections after an answer.
MOST_CONNECTIONS = 10_000
PORT_WAIT_SECONDS = 60
# One of so many connections closes in the middle of a request.
BROKEN_CONNECTIONS = 10
SOCKET_TIMEOUT_SECONDS = 120

# `None` and `Some` in the JSON of `std.json`.
NO_ITEM = {"tag": 0, "value": None}

ALLOCATOR = {"MallocSpaceEfficient": "1", "MALLOC_ARENA_MAX": "1"}

PANIC = re.compile(r"^Liyana panic", re.MULTILINE)
LEAK = re.compile(r'^.*"(?:memory_leak|open_handle|memory_error)_detected".*$', re.MULTILINE)


class SoakError(Exception):
    pass


def memory_of(pid: int) -> int:
    """The bytes of memory that belong to the process, see above."""
    if sys.platform == "darwin":
        # struct rusage_info_v0: a UUID, then 64-bit numbers.
        usage = (ctypes.c_uint64 * 32)()
        system = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
        if system.proc_pid_rusage(pid, 0, ctypes.byref(usage)) != 0:
            raise SoakError(f"no memory usage: {os.strerror(ctypes.get_errno())}")
        return usage[9]
    status = Path(f"/proc/{pid}/status").read_text(encoding="utf-8")
    sizes = dict(re.findall(r"^(VmRSS|VmSwap):\s+(\d+) kB$", status, re.MULTILINE))
    return sum(int(size) for size in sizes.values()) * 1024


class Connection:
    def __init__(self, address: tuple[str, int]) -> None:
        self.socket = self.connected(address)
        self.socket.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)

    @staticmethod
    def connected(address: tuple[str, int]) -> socket.socket:
        """Waits while the system has no free port for a client."""
        end = time.monotonic() + PORT_WAIT_SECONDS
        while True:
            try:
                return socket.create_connection(address, SOCKET_TIMEOUT_SECONDS)
            except OSError as error:
                if error.errno != errno.EADDRNOTAVAIL or time.monotonic() > end:
                    raise
            time.sleep(0.5)

    def close(self) -> None:
        self.socket.close()

    def send(self, method: str, target: str, body: str) -> tuple[int, str]:
        """Sends one request and returns the status and the body of the answer."""
        head = f"{method} {target} HTTP/1.1\r\nhost: soak\r\ncontent-length: {len(body)}\r\n\r\n"
        self.socket.sendall((head + body).encode())
        data = b""
        while b"\r\n\r\n" not in data:
            data += self.receive()
        head_bytes, _, rest = data.partition(b"\r\n\r\n")
        lines = head_bytes.decode().split("\r\n")
        headers = dict(line.lower().split(": ", 1) for line in lines[1:])
        length = int(headers["content-length"])
        while len(rest) < length:
            rest += self.receive()
        if len(rest) != length:
            raise SoakError(f"{len(rest)} bytes instead of {length} for {method} {target}")
        return int(lines[0].split(" ")[1]), rest.decode()

    def receive(self) -> bytes:
        data = self.socket.recv(65536)
        if not data:
            raise SoakError("the server closed the connection")
        return data


class Client:
    """Sends requests one after the other, and knows what it must get back. Its
    customers belong to it alone, so other clients do not change their numbers.
    """

    def __init__(self, number: int, address: tuple[str, int], per_connection: int) -> None:
        self.number = number
        self.address = address
        self.per_connection = per_connection
        self.sent = 0
        self.connections = 0
        self.connection: Connection | None = None
        # Orders and the sum of their prices, for each customer.
        self.accounts: dict[str, tuple[int, int]] = {}
        # What the log of the server must have for each route.
        self.routes = {1: 0, 2: 0, 3: 0, 5: 0}
        self.panics = 0

    def run(self, count: int) -> None:
        for _ in range(count):
            if self.connection is None or self.sent % self.per_connection == 0:
                self.connect()
            kind = KINDS[self.sent % len(KINDS)]
            self.sent += 1
            kind(self, self.sent)

    def connect(self) -> None:
        self.disconnect()
        self.connections += 1
        self.connection = Connection(self.address)
        if self.connections % BROKEN_CONNECTIONS == 0:
            self.connection.socket.sendall(b"POST /orders HTTP/1.1\r\ncontent-length: 99\r\n\r\n{")
            self.connection.close()
            self.connection = Connection(self.address)

    def disconnect(self) -> None:
        if self.connection is not None:
            self.connection.close()
            self.connection = None

    def expect(
        self, method: str, target: str, body: str, status: int, answer: object, route: int = 0
    ) -> None:
        assert self.connection is not None
        if route:
            self.routes[route] += 1
        got_status, text = self.connection.send(method, target, body)
        got = json.loads(text) if got_status == 200 else text
        if (got_status, got) != (status, answer):
            raise SoakError(
                f"{method} {target} {body}: {got_status} {text!r}, not {status} {answer!r}"
            )

    def customer(self, number: int) -> str:
        return f"customer-{self.number}-{number % CUSTOMERS}"

    def order(self, number: int) -> None:
        customer = self.customer(number // len(KINDS))
        items = [{"name": f"item {number % 7}", "count": 1 + number % 5, "price": number % 90}]
        if number % 2 == 0:
            items.append({"name": "a second item with a long name", "count": 2, "price": 15})
        total = sum(item["count"] * item["price"] for item in items)
        orders, spent = self.accounts.get(customer, (0, 0))
        self.accounts[customer] = (orders + 1, spent + total)
        second = {"tag": 1, "value": items[1]} if len(items) == 2 else NO_ITEM
        body = {"id": number, "customer": customer, "first": items[0], "second": second}
        receipt = {
            "order": number,
            "customer": customer,
            "names": "+".join(item["name"] for item in items),
            "total": total,
        }
        self.expect("POST", "/orders", json.dumps(body), 200, receipt, 1)

    def show(self, number: int) -> None:
        customer = self.customer(number // len(KINDS))
        orders, spent = self.accounts[customer]
        account = {"customer": customer, "orders": orders, "spent": spent}
        self.expect("GET", f"/customers/{customer}", "", 200, account, 2)

    def report(self, number: int) -> None:
        parts, size = 1 + number // len(KINDS) % 4, 5 * (1 + number // len(KINDS) % 20)
        result = {f"part {part}": part * size * (size - 1) // 2 for part in range(parts)}
        result["values"] = parts * size
        self.expect("GET", f"/reports/{parts}?size={size}", "", 200, result, 3)

    def average(self, number: int) -> None:
        if number // len(KINDS) % 2 == 0:
            customer = self.customer(number // len(KINDS))
            orders, spent = self.accounts[customer]
            self.expect("GET", f"/averages/{customer}", "", 200, spent // orders, 5)
            return
        self.panics += 1
        self.expect("GET", "/averages/nobody", "", 500, "", 5)
        assert self.connection is not None
        if self.connection.socket.recv(1):
            raise SoakError("the server sent more than the answer after a panic")
        self.disconnect()

    def refused(self, number: int) -> None:
        match number // len(KINDS) % 5:
            case 0:
                self.expect("POST", "/orders", '{"id": 1, "customer', 400, "not a valid order", 1)
            case 1:
                body = '{"id": 1, "customer": "nobody", "first": {"name": "no price"}}'
                self.expect("POST", "/orders", body, 400, "not a valid order", 1)
            case 2:
                item = {"name": "ink", "count": 0, "price": 1}
                body = {"id": 7, "customer": "nobody", "first": item, "second": NO_ITEM}
                self.expect("POST", "/orders", json.dumps(body), 400, "order 7 has no ink", 1)
            case 3:
                self.expect("GET", "/customers/nobody", "", 404, "not found", 2)
            case _:
                self.expect("GET", f"/nothing/{number}", "", 404, "not found")


# The requests of a client, in turns.
KINDS = (
    Client.order,
    Client.show,
    Client.order,
    Client.report,
    Client.order,
    Client.average,
    Client.order,
    Client.refused,
)


def build(aic: str, scratch: Path, is_checked: bool) -> Path:
    program = scratch / ("server-checked" if is_checked else "server")
    command = [aic, "build", str(SERVER), "--release", "-o", str(program)]
    env = dict(os.environ, TMPDIR=str(scratch), LIYANA_CHECK_LEAKS=str(int(is_checked)))
    result = subprocess.run(command, cwd=examples.ROOT, env=env, capture_output=True, text=True)
    if result.returncode != 0:
        raise SoakError(f"the server does not compile:\n{result.stdout}{result.stderr}")
    return program


def growth_of(sizes: list[int]) -> float:
    """How much the memory grew in the last round, in percent of the first value of all.
    A second round starts where the first one ended."""
    start = sizes[TENTHS - 1] if len(sizes) > TENTHS else sizes[0]
    return 100 * (sizes[-1] - start) / sizes[0]


def measured(after_a_tenth: Callable[[], int], limit: float) -> list[int]:
    """The memory after each tenth of the requests, which `after_a_tenth` sends. When it
    grew by more than `limit` percent, a second round follows."""
    sizes = [after_a_tenth() for _ in range(TENTHS)]
    if growth_of(sizes) > limit:
        sizes += [after_a_tenth() for _ in range(TENTHS)]
    return sizes


def soak(program: Path, count: int, limit: float) -> list[int]:
    """Sends `count` requests and returns the memory after each tenth. When it grew by
    more than `limit` percent, a second round follows with as many requests."""
    # A file, because nobody reads a pipe while the server writes its panics.
    log = program.with_suffix(".log")
    with log.open("w") as stderr:
        server = subprocess.Popen(
            [str(program)],
            env=dict(os.environ, **ALLOCATOR, LIYANA_BACKTRACE="0"),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=stderr,
            text=True,
            start_new_session=True,
        )
    try:
        assert server.stdout is not None
        host, _, port = server.stdout.readline().strip().rpartition(":")
        if not port:
            raise SoakError("the server did not start")
        address = (host, int(port))
        per_connection = max(REQUESTS_PER_CONNECTION, count // MOST_CONNECTIONS)
        clients = [Client(number, address, per_connection) for number in range(CLIENTS)]
        with concurrent.futures.ThreadPoolExecutor(CLIENTS) as pool:

            def after_a_tenth() -> int:
                each = count // TENTHS // CLIENTS
                list(pool.map(lambda client: client.run(each), clients))
                return memory_of(server.pid)

            sizes = measured(after_a_tenth, limit)
        if growth_of(sizes) > limit and sys.platform == "darwin":
            # Says which kind of memory grew: blocks, stacks or the pages of the program.
            subprocess.run(["vmmap", "-summary", str(server.pid)], stdout=sys.stderr, timeout=60)
        for client in clients:
            client.disconnect()
        stop = Connection(address)
        if stop.send("POST", "/stop", "") != (200, '"stopping"'):
            raise SoakError("the server does not stop")
        stop.close()
        output, _ = server.communicate(timeout=SOCKET_TIMEOUT_SECONDS)
        errors = log.read_text(encoding="utf-8")
        if found := LEAK.search(errors):
            raise SoakError(found.group(0))
        if server.returncode != 0:
            raise SoakError(f"the server ended with {server.returncode}")
        panics = sum(c.panics for c in clients)
        if len(PANIC.findall(errors)) != panics:
            raise SoakError(f"{len(PANIC.findall(errors))} panics, not {panics}")
        expected = {f"route {route}": sum(c.routes[route] for c in clients) for route in (1, 2, 3, 5)}
        expected.update({"route 4": 1, "answered": sum(c.sent for c in clients) + 1})
        counts = {name: int(n) for name, n in (s.rsplit(" ", 1) for s in output.splitlines())}
        if counts != expected:
            raise SoakError(f"the server counted {counts}, not {expected}")
        return sizes
    except (OSError, SoakError) as error:
        examples.stop_group(server.pid)
        server.communicate()
        raise SoakError(f"{error}\n{log.read_text(encoding='utf-8')[-2000:]}") from error
    finally:
        examples.stop_group(server.pid)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--requests", type=int, default=SMALL_RUN)
    parser.add_argument("--limit", type=float, default=5.0, help="allowed growth in percent")
    parser.add_argument(
        "--liyana", "--aic", dest="aic", help="use this compiler instead of building one"
    )
    options = parser.parse_args()
    if options.requests < TENTHS * CLIENTS * len(KINDS) * CUSTOMERS:
        parser.error("too few requests: after the first tenth, each customer must exist")
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))

    aic = examples.compiler(options)
    is_good = True
    with tempfile.TemporaryDirectory(prefix="liyana-soak.") as name:
        for is_checked in (False, True):
            build_name = "with --check-leaks" if is_checked else "normal build"
            try:
                program = build(aic, Path(name), is_checked)
                started = time.monotonic()
                sizes = soak(program, options.requests, options.limit)
            except SoakError as error:
                print(f"memory-soak: FAILED {build_name}: {error}", file=sys.stderr)
                return 1
            seconds = time.monotonic() - started
            growth = growth_of(sizes)
            sent = options.requests * len(sizes) // TENTHS
            print(f"memory-soak: {build_name}: {sent} requests in {seconds:.0f} s")
            print("  KiB after each tenth:", *(size // 1024 for size in sizes[:TENTHS]))
            if len(sizes) > TENTHS:
                print(f"  from the first to the last: {growth_of(sizes[:TENTHS]):+.1f} %")
                print("  second round, KiB:", *(size // 1024 for size in sizes[TENTHS:]))
                print(f"  more in the second round: {growth:+.1f} %", flush=True)
            else:
                print(f"  from the first to the last: {growth:+.1f} %", flush=True)
            if growth > options.limit:
                print(f"memory-soak: FAILED {build_name}: the memory grows", file=sys.stderr)
                is_good = False
    return 0 if is_good else 1


if __name__ == "__main__":
    sys.exit(main())
