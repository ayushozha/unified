"""Serve HTTPS and secure WebSocket requests on a private WASIX loopback address."""

import asyncio
import json
import socket
import ssl
import sys
from contextlib import asynccontextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

import aiohttp
import httpx
import requests
import urllib3
from aiohttp import web
from websockets.asyncio.client import connect

HOST = "127.0.0.1"
CERT = "cert.pem"
KEY = "key.pem"
TIMEOUT = 10


async def echo(request):
    return web.Response(body=await request.read())


async def duplex(request):
    ws = web.WebSocketResponse()
    await ws.prepare(request)
    async for message in ws:
        if message.type == aiohttp.WSMsgType.BINARY:
            await ws.send_bytes(message.data)
    return ws


@asynccontextmanager
async def server(identity):
    app = web.Application()
    app.router.add_post("/echo", echo)
    app.router.add_get("/ws", duplex)
    runner = web.AppRunner(app)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    with TemporaryDirectory(dir="/workspace") as temp:
        cert, key = Path(temp) / CERT, Path(temp) / KEY
        cert.write_text(identity[CERT])
        key.write_text(identity[KEY])
        context.load_cert_chain(cert, key)
        key.unlink()
        await runner.setup()
        with socket.socket() as sock:
            sock.bind((HOST, 0))
            port = sock.getsockname()[1]
            await web.SockSite(runner, sock, ssl_context=context).start()
            try:
                yield port, str(cert)
            finally:
                await runner.cleanup()


def blocking(url, data, context, cert):
    with requests.Session() as session:
        session.trust_env = False
        result = session.post(url, data=data, verify=cert, timeout=TIMEOUT)
        result.raise_for_status()
    with urllib3.PoolManager(ssl_context=context) as pool:
        other = pool.request("POST", url, body=data, retries=False, timeout=TIMEOUT)
        if other.status != 200:
            raise ValueError("unexpected response")
        return [result.content.hex(), other.data.hex()]


async def check(port, cert, data):
    context = ssl.create_default_context(cafile=cert)
    url = f"https://{HOST}:{port}/echo"
    answers = await asyncio.to_thread(blocking, url, data, context, cert)
    async with httpx.AsyncClient(verify=context, trust_env=False, timeout=TIMEOUT) as client:
        result = await client.post(url, content=data)
        result.raise_for_status()
        answers.append(result.content.hex())
    async with (
        aiohttp.ClientSession() as client,
        client.post(url, data=data, ssl=context) as response,
    ):
        response.raise_for_status()
        answers.append((await response.read()).hex())
    async with connect(f"wss://{HOST}:{port}/ws", ssl=context, proxy=None, open_timeout=TIMEOUT) as ws:
        await ws.send(data)
        answers.append((await ws.recv()).hex())
    return answers


async def main():
    options = json.load(sys.stdin)
    async with server(options["identity"]) as (port, cert):
        answers = await check(port, cert, bytes.fromhex(options["data"]))
        print(json.dumps(answers))


if __name__ == "__main__":
    asyncio.run(asyncio.wait_for(main(), TIMEOUT * 4))
