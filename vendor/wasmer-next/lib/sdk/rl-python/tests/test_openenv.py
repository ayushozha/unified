"""Real OpenEnv client and server over a private loopback connection."""

import asyncio
import http.client
import json
import logging
import socket
from pathlib import Path
from urllib.parse import urlsplit

import pytest

pytest.importorskip("openenv.core")
from openenv.core.containers.runtime.providers import RuntimeProvider
from pydantic import ValidationError
from wasmer_rl import World
from wasmer_rl.openenv import WasmerOpenEnvClient, WasmerOpenEnvProvider
from websockets.asyncio.client import connect
from websockets.exceptions import InvalidStatus

SOURCE = Path(__file__).resolve().parents[2] / "world/tests/fixtures/episode.wat"


@pytest.fixture
def world():
    return World.create(SOURCE.read_bytes())


@pytest.fixture
def provider(world):
    server = WasmerOpenEnvProvider(world, actions=4, max_sessions=2)
    try:
        yield server
    finally:
        server.stop()


def test_runtime_provider_and_sessions(provider, world, caplog):
    assert isinstance(provider, RuntimeProvider)
    world.reset(seed=55)

    async def run():
        owner = await WasmerOpenEnvClient.from_env("wasmer/world", use_docker=False, provider=provider)
        async with owner, WasmerOpenEnvClient(base_url=provider.base_url) as other:
            initial = await asyncio.gather(owner.reset(seed=4, episode_id="A"), other.reset(seed=7))
            assert [r.observation.value for r in initial] == [4, 7]
            assert all(r.reward is None and not r.done for r in initial)
            a, b = await asyncio.gather(owner.step(1), other.step(0))
            assert (a.observation.value, a.reward, a.done) == (5, 1.0, False)
            assert b.observation.value == 7
            assert (await owner.state()).episode_id == "A"
            assert (await other.state()).episode_id != "A"
            assert (await owner.state()).step_count == 1
            assert (await owner.reset(seed=80)).observation.value == 80
            assert (await owner.state()).step_count == 0
            assert (await other.step(1)).observation.value == 8
            assert (await other.state()).step_count == 2
        with pytest.raises(RuntimeError, match="stopped"):
            _ = provider.base_url

    asyncio.run(run())
    assert world.step(0)[0] == 55
    assert not [r for r in caplog.records if r.levelno >= logging.ERROR]


@pytest.mark.parametrize(("action", "flag"), [(2, "terminated"), (3, "truncated")])
def test_terminal_and_invalid_steps(provider, action, flag):
    async def run():
        client = await WasmerOpenEnvClient.from_env("local", use_docker=False, provider=provider)
        async with client:
            with pytest.raises(RuntimeError):
                await client.step(1)
            await client.reset(seed=5, episode_id="original")
            with pytest.raises(RuntimeError):
                await client.reset(seed=99, episode_id="failed")
            assert (await client.state()).episode_id == "original"
            for invalid in (True, 1.5, "1"):
                with pytest.raises(ValidationError):
                    await client.step(invalid)
            for invalid in (-1, 4):
                with pytest.raises(RuntimeError):
                    await client.step(invalid)
            assert (await client.state()).step_count == 0
            final = await client.step(action)
            assert final.done and getattr(final.observation, flag)
            assert final.observation.terminated != final.observation.truncated
            assert final.observation.value == 5 + action
            with pytest.raises(RuntimeError):
                await client.step(1)
            assert (await client.state()).step_count == 1
            await client.reset(seed=2)
            assert (await client.step(1)).observation.value == 3

    asyncio.run(run())


def test_private_endpoint_and_restart(provider):
    url = provider.start()
    provider.wait_for_ready()
    parts = urlsplit(url)
    assert parts.hostname == "127.0.0.1"
    conn = http.client.HTTPConnection(parts.hostname, parts.port, timeout=3)
    try:
        for path, status in [("/health", 404), (parts.path + "/health", 200), (parts.path + "/docs", 404)]:
            conn.request("GET", path)
            resp = conn.getresponse()
            assert resp.status == status
            resp.read()
    finally:
        conn.close()

    async def run():
        ws = url.replace("http://", "ws://")
        with pytest.raises(InvalidStatus):
            async with connect(ws + "/ws", origin="https://example.invalid", proxy=None):
                pytest.fail("unexpected browser access")
        with pytest.raises(InvalidStatus):
            async with connect(ws + "x/ws", proxy=None):
                pytest.fail("unexpected path accepted")

    asyncio.run(run())
    with pytest.raises(RuntimeError):
        provider.start()
    provider.stop()
    provider.stop()
    with pytest.raises(RuntimeError):
        provider.wait_for_ready()
    assert provider.start(port=parts.port) != url
    provider.wait_for_ready()


def test_session_limit_and_disconnect(world):
    provider = WasmerOpenEnvProvider(world, actions=2)
    with provider:
        provider.wait_for_ready()

        async def run():
            async with WasmerOpenEnvClient(base_url=provider.base_url) as first:
                await first.reset(seed=9)
                # The server sends a capacity error and closes before the first request.
                url = provider.base_url.replace("http://", "ws://") + "/ws"
                async with connect(url, proxy=None) as extra:
                    error = json.loads(await asyncio.wait_for(extra.recv(), timeout=3))
                    assert error["type"] == "error"
                    assert error["data"]["code"] == "CAPACITY_REACHED"
                    assert error["data"]["max_sessions"] == error["data"]["active_sessions"] == 1
                assert (await first.step(1)).observation.value == 10

        asyncio.run(run())


def test_port_collision_and_recovery(provider):
    with socket.create_server(("127.0.0.1", 0)) as sock, pytest.raises(OSError):
        provider.start(port=sock.getsockname()[1])
    provider.start()
    provider.wait_for_ready()


@pytest.mark.parametrize(
    "options",
    [{"workers": 2}, {"env_vars": {"A": "B"}}, {"port": -1}, {"port": True}, {"project_path": "no"}],
)
def test_fail_closed_options(provider, options):
    with pytest.raises(ValueError):
        provider.start(**options)
    with pytest.raises(RuntimeError):
        _ = provider.base_url
