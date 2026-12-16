"""OpenEnv runtime for local, discrete Wasmer worlds."""

import math
import secrets
import socket
import threading
import time
from functools import partial

import uvicorn
from openenv.core.client_types import StepResult
from openenv.core.containers.runtime.providers import RuntimeProvider
from openenv.core.env_client import EnvClient
from openenv.core.env_server.http_server import create_fastapi_app
from openenv.core.env_server.interfaces import Environment
from openenv.core.env_server.types import Action, Observation, State
from pydantic import StrictInt
from starlette.websockets import WebSocketDisconnect

from .gymnasium import WorldEnv

_HOST = "127.0.0.1"


class _Action(Action):
    value: StrictInt


class _Observation(Observation):
    value: int
    terminated: bool = False
    truncated: bool = False


class WasmerOpenEnvClient(EnvClient[int, _Observation, State]):
    """Standard OpenEnv client with an integer action and observation value."""

    def _step_payload(self, action):
        return _Action(value=action).model_dump()

    def _parse_result(self, payload):
        obs = _Observation(**payload["observation"], reward=payload["reward"], done=payload["done"])
        return StepResult(observation=obs, reward=obs.reward, done=obs.done)

    def _parse_state(self, payload):
        return State.model_validate(payload)


class _Session(Environment):
    SUPPORTS_CONCURRENT_SESSIONS = True

    def __init__(self, template, actions):
        super().__init__()
        self._env = WorldEnv(template, actions)
        self._state = State()

    def reset(self, seed=None, episode_id=None, **kwargs):
        if kwargs:
            raise ValueError("unsupported reset option")
        state = State(episode_id=secrets.token_hex(16) if episode_id is None else episode_id)
        value, _ = self._env.reset(seed=seed)
        self._state = state
        return _Observation(value=value)

    def step(self, action, timeout_s=None, **kwargs):
        if timeout_s is not None or kwargs:
            raise ValueError("unsupported step option")
        value, reward, terminated, truncated, _ = self._env.step(action.value)
        self._state.step_count += 1
        return _Observation(
            value=value,
            reward=reward,
            done=terminated or truncated,
            terminated=terminated,
            truncated=truncated,
        )

    @property
    def state(self):
        return self._state

    def close(self):
        self._env.close()


class WasmerOpenEnvProvider(RuntimeProvider):
    """Own a loopback OpenEnv WebSocket server with one fork per session."""

    def __init__(self, world, *, actions: int, max_sessions: int = 1):
        if type(max_sessions) is not int or max_sessions < 1:
            raise ValueError("max_sessions must be positive")
        self._factory = partial(_Session, world.fork(), actions)
        self._factory().close()  # Validate the action space before binding.
        self._limit = max_sessions
        self._thread = None
        self._url = None

    @property
    def base_url(self):
        if self._url is None:
            raise RuntimeError("provider is stopped")
        return self._url

    def start(self, port=None, env_vars=None, workers=1, **kwargs):
        if self._thread is not None:
            raise RuntimeError("provider already started")
        if env_vars or kwargs or type(workers) is not int or workers != 1:
            raise ValueError("use one worker without runtime overrides")
        if port is not None and (type(port) is not int or not 0 <= port <= 65535):
            raise ValueError("invalid port")
        app = create_fastapi_app(self._factory, _Action, _Observation, max_concurrent_envs=self._limit)
        prefix = "/" + secrets.token_urlsafe(24)

        async def endpoint(scope, receive, send):
            if scope["type"] == "websocket":
                if scope["path"] != prefix + "/ws" or b"origin" in dict(scope["headers"]):
                    await send({"type": "websocket.close", "code": 1008})
                    return
            elif scope["type"] == "http" and scope["path"] != prefix + "/health":
                await send({"type": "http.response.start", "status": 404, "headers": []})
                await send({"type": "http.response.body", "body": b""})
                return
            if scope["type"] in ("http", "websocket"):
                scope = dict(scope, path=scope["path"][len(prefix) :])
            try:
                await app(scope, receive, send)
            except WebSocketDisconnect:
                # OpenEnv 0.3 can close an already disconnected socket after destroying its session.
                if scope["type"] != "websocket":
                    raise

        config = uvicorn.Config(
            endpoint,
            host=_HOST,
            log_config=None,
            access_log=False,
            proxy_headers=False,
            ws="websockets-sansio",
            ws_max_size=65536,
            timeout_graceful_shutdown=2,
        )
        self._server = uvicorn.Server(config)
        sock = socket.create_server((_HOST, port or 0))
        url = f"http://{_HOST}:{sock.getsockname()[1]}{prefix}"

        def run():
            with sock:
                self._server.run(sockets=[sock])

        thread = threading.Thread(target=run, daemon=True)
        try:
            thread.start()
        except BaseException:
            sock.close()
            raise
        self._thread = thread
        self._url = url
        return url

    def wait_for_ready(self, timeout_s=30.0):
        if not math.isfinite(timeout_s) or timeout_s < 0:
            raise ValueError("invalid startup timeout")
        deadline = time.monotonic() + timeout_s
        while self._thread is not None and self._thread.is_alive():
            if self._server.started:
                return
            if time.monotonic() >= deadline:
                self.stop()
                raise TimeoutError("OpenEnv startup timed out")
            self._thread.join(0.005)
        self.stop()
        raise RuntimeError("OpenEnv is not running")

    def stop(self):
        if self._thread is not None:
            self._server.should_exit = True
            self._thread.join(5)
            if self._thread.is_alive():
                raise TimeoutError("OpenEnv shutdown timed out")
            self._thread = self._url = self._server = None
