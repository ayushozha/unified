"""Trusted guest script for the host TLS fixture. Only the public certificate is needed."""

import asyncio
import json
import socket
import ssl
import sys
from time import perf_counter_ns

import aiohttp
import httpx


async def post(settings):
    address = settings["host"]
    with socket.socket() as sock:
        sock.settimeout(5)
        try:
            sock.connect((address, settings["denied"]))
        except PermissionError:
            pass
        else:
            raise AssertionError("excluded port was reachable")

    context = ssl.create_default_context(cadata=settings["ca"])
    url = f"https://{address}:{settings['port']}/echo"
    answers, times = [], []
    if settings["client"] == "httpx":
        client = httpx.AsyncClient(verify=context, trust_env=False, timeout=10)
    elif settings["client"] == "aiohttp":
        client = aiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=10))
    else:
        raise ValueError("unknown client")
    async with client:
        for encoded in settings["data"]:
            body = bytes.fromhex(encoded)
            start = perf_counter_ns()
            if isinstance(client, httpx.AsyncClient):
                r = await client.post(url, content=body)
                r.raise_for_status()
                reply = r.content
            else:
                async with client.post(url, data=body, ssl=context, allow_redirects=False) as r:
                    r.raise_for_status()
                    reply = await r.read()
            times.append(perf_counter_ns() - start)
            answers.append(reply.hex())
    return times, answers


print(json.dumps(asyncio.run(post(json.loads(sys.stdin.buffer.read())))))
