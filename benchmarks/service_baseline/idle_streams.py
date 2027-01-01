#!/usr/bin/env python3
"""Measure an idle_streams.liy release build over real loopback TCP and TLS sockets."""

import argparse
import ctypes
import json
import os
import platform
import resource
import select
import socket
import ssl
import statistics
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path


def cpu_clock(pid):
    """Return a nanosecond CPU clock for the server process, including all its tasks."""
    if platform.system() == "Darwin":
        proc = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
        # PROC_PIDTASKINFO. The third and fourth 64-bit counters are user and system time.
        info = (ctypes.c_uint64 * 12)()
        # These counters use Mach ticks, which can be longer than a nanosecond.
        timebase = (ctypes.c_uint32 * 2)()
        if ctypes.CDLL(None).mach_timebase_info(ctypes.byref(timebase)):
            raise RuntimeError("mach_timebase_info failed")

        def read():
            size = proc.proc_pidinfo(pid, 4, 0, ctypes.byref(info), ctypes.sizeof(info))
            if size != ctypes.sizeof(info):
                raise OSError(ctypes.get_errno(), "proc_pidinfo")
            return (info[2] + info[3]) * timebase[0] // timebase[1]

        return read
    libc = ctypes.CDLL(None)
    clock = ctypes.c_int()
    err = libc.clock_getcpuclockid(pid, ctypes.byref(clock))
    if err:
        raise OSError(err, os.strerror(err))
    return lambda: time.clock_gettime_ns(clock.value)


def echo(client, data=b"x"):
    client.sendall(data)
    if client.recv(1) != data:
        raise RuntimeError("wrong echo or early close")


@contextmanager
def connected(server, protocol, count, cert, key):
    args = [server, protocol, str(count), cert, key]
    context = ssl.create_default_context(cafile=str(cert))
    clients = []
    with subprocess.Popen(args, stdout=subprocess.PIPE, text=True) as process:
        try:
            if not select.select([process.stdout], [], [], 20)[0]:
                raise TimeoutError("server did not start")
            address = process.stdout.readline().strip()
            if not address.startswith("127.0.0.1:"):
                raise RuntimeError(f"invalid loopback address {address!r}")
            port = int(address.rsplit(":", 1)[1])
            for _ in range(count):
                client = socket.create_connection(("127.0.0.1", port), timeout=20)
                clients.append(client)
                client.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                if protocol == "tls":
                    client = context.wrap_socket(client, server_hostname="localhost")
                    clients[-1] = client
                echo(client)
            yield clients, process.pid
            for client in clients:
                echo(client, b".")
            if process.wait(timeout=30):
                raise RuntimeError(f"server exited with {process.returncode}")
        finally:
            for client in clients:
                client.close()
            if process.poll() is None:
                process.kill()


def idle(server, protocol, cert, key, count, seconds):
    with connected(server, protocol, count, cert, key) as (_, pid):
        cpu = cpu_clock(pid)
        time.sleep(1)  # Let the last connection settle before measuring the server.
        begin, used = time.monotonic_ns(), cpu()
        time.sleep(seconds)
        used, elapsed = cpu() - used, time.monotonic_ns() - begin
    return dict(connections=count, seconds=elapsed / 1e9, cpu_ms=used / 1e6,
                core_percent=100 * used / elapsed)


def latency(server, protocol, cert, key, requests):
    with connected(server, protocol, 1, cert, key) as ([client], _):
        for _ in range(500):
            echo(client)
        samples = []
        for _ in range(requests):
            start = time.perf_counter_ns()
            echo(client)
            samples.append(time.perf_counter_ns() - start)
    samples.sort()
    return dict(requests=requests, median_us=statistics.median(samples) / 1000,
                mean_us=statistics.mean(samples) / 1000, p95_us=samples[requests * 95 // 100] / 1000)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("servers", nargs="+", type=Path, help="one or more release builds")
    parser.add_argument("--connections", type=int, default=1000)
    parser.add_argument("--seconds", type=float, default=8, help="zero skips idle measurement")
    parser.add_argument("--requests", type=int, default=10000, help="zero skips latency")
    parser.add_argument("--rounds", type=int, default=1)
    parser.add_argument("--protocol", choices=["tcp", "tls"], action="append")
    args = parser.parse_args()
    if args.connections < 1 or args.rounds < 1 or args.seconds < 0 or args.requests < 0:
        parser.error("invalid measurement size")
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    needed = 3 * (args.connections if args.seconds else 1) + 64
    if soft != resource.RLIM_INFINITY and soft < needed:
        resource.setrlimit(resource.RLIMIT_NOFILE, (needed, hard))
    with tempfile.TemporaryDirectory() as tmp:
        cert, key = Path(tmp) / "cert.pem", Path(tmp) / "key.pem"
        subprocess.run(["openssl", "req", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                        "-nodes", "-x509", "-days", "1", "-subj", "/CN=localhost",
                        "-addext", "subjectAltName=DNS:localhost", "-out", cert, "-keyout", key],
                       check=True, capture_output=True)
        for protocol in args.protocol or ["tcp", "tls"]:
            for turn in range(args.rounds):
                for server in (args.servers[::-1] if turn % 2 else args.servers):
                    binary = server.resolve(strict=True)
                    record = dict(system=platform.system(), arch=platform.machine(),
                                  server=server.name, protocol=protocol, round=turn + 1)
                    if args.seconds:
                        result = idle(binary, protocol, cert, key, args.connections, args.seconds)
                        print(json.dumps({**record, **result}), flush=True)
                    if args.requests:
                        result = latency(binary, protocol, cert, key, args.requests)
                        print(json.dumps({**record, **result}), flush=True)


if __name__ == "__main__":
    main()
