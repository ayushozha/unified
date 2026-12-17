"""The same agent on each durable execution product, for benchmarks/wlk/http_cassette.py.

Each agent makes COUNT sequential POST calls to the loopback provider, one per order
number, and returns the provider's effect numbers. Running the same command again
after a crash resumes the same workflow. Competitor code follows each product's
documented Python API. Keyed runs pass the product's recommended stable
Idempotency-Key; unkeyed runs use the product defaults.

Usage: python durable_agents.py SYSTEM LABEL COUNT URL STATE KEYED
"""

import asyncio
import json
import os
import sys
from contextlib import closing
from datetime import timedelta
from http.client import HTTPConnection
from pathlib import Path
from urllib.parse import urlsplit

TEMPORAL_PORT = 17233
RESTATE_ENDPOINT = ("127.0.0.1", 19080)
# Shortest settings that stay safe for 1-10 ms calls on a loaded machine.
TIMEOUT = timedelta(seconds=2)
RETRY = timedelta(milliseconds=100)


def body(label, order):
    return json.dumps({"label": label, "order": order}).encode()


def send(url, data, key):
    """One POST on a new connection, like wasmer_rl.cassette.HttpOperation.send."""
    parts = urlsplit(url)
    with closing(HTTPConnection(parts.hostname, parts.port, timeout=5)) as conn:
        # Lets the provider stop the worker that sent a request when several are running.
        headers = {
            "Content-Type": "application/json",
            "Content-Length": str(len(data)),
            "X-Worker-Pid": str(os.getpid()),
        }
        if key:
            headers["Idempotency-Key"] = key
        conn.request("POST", parts.path, body=data, headers=headers)
        with conn.getresponse() as response:
            raw = response.read()
            if response.status != 200:
                raise RuntimeError("provider error")
    return json.loads(raw)["effect"]


def raw(label, count, url, _state, _keyed):
    return [send(url, body(label, i), None) for i in range(count)]


def cassette_host(label, count, url, state, keyed):
    from wasmer_rl.cassette import KEY_HEADER, HttpCassette, HttpOperation

    with HttpCassette(state, label.encode()) as cassette:
        operation = HttpOperation(url, key_header=KEY_HEADER if keyed else None)
        charge = cassette.tools({"charge": operation})["charge"]
        return [json.loads(charge(body(label, i))[3:])["effect"] for i in range(count)]


def cassette_guest(label, count, url, state, keyed, *, standby=False):
    sys.path.insert(
        0, str(Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/rl-python/tests")
    )
    from cassette_agent import attempt

    return attempt(state, url, count, label, key_header="Idempotency-Key" if keyed else None, standby=standby)


def dbos(label, count, url, state, keyed):
    from dbos import DBOS, SetWorkflowID
    from dbos._error import DBOSNonExistentWorkflowError

    DBOS(config={"name": "agt22", "system_database_url": state, "log_level": "WARNING"})

    @DBOS.step()
    def charge(order):
        key = f"{DBOS.workflow_id}-{order}" if keyed else None
        return send(url, body(label, order), key)

    @DBOS.workflow()
    def agent(n):
        return [charge(i) for i in range(n)]

    DBOS.launch()
    try:
        # A pending workflow was already resumed by launch().
        handle = DBOS.retrieve_workflow(label)
    except DBOSNonExistentWorkflowError:
        with SetWorkflowID(label):
            handle = DBOS.start_workflow(agent, count)
    result = handle.get_result()
    DBOS.destroy()
    return result


try:
    from temporalio import activity, workflow
except ImportError:  # The cassette runs in a separate environment without Temporal.
    workflow = None

if workflow is not None:

    @activity.defn(name="charge")
    def temporal_charge(request: list) -> int:
        url, label, order, keyed = request
        info = activity.info()
        return send(url, body(label, order), f"{info.workflow_id}-{info.activity_id}" if keyed else None)

    @workflow.defn(name="Agent", sandboxed=False)
    class TemporalAgent:
        @workflow.run
        async def run(self, request: list) -> list:
            from temporalio.common import RetryPolicy

            url, count, keyed, local = request
            call = workflow.execute_local_activity if local else workflow.execute_activity
            policy = RetryPolicy(initial_interval=RETRY)
            label = workflow.info().workflow_id
            return [
                await call(
                    temporal_charge,
                    [url, label, i, keyed],
                    start_to_close_timeout=TIMEOUT,
                    retry_policy=policy,
                )
                for i in range(count)
            ]


def temporal(label, count, url, _state, keyed, *, local=False):
    from concurrent.futures import ThreadPoolExecutor

    from temporalio.client import Client
    from temporalio.exceptions import WorkflowAlreadyStartedError
    from temporalio.worker import UnsandboxedWorkflowRunner, Worker

    async def main():
        client = await Client.connect(f"127.0.0.1:{TEMPORAL_PORT}")
        queue = "agt22-local" if local else "agt22"
        with ThreadPoolExecutor(4) as pool:
            async with Worker(
                client,
                task_queue=queue,
                workflows=[TemporalAgent],
                activities=[temporal_charge],
                activity_executor=pool,
                workflow_runner=UnsandboxedWorkflowRunner(),
                sticky_queue_schedule_to_start_timeout=TIMEOUT,
            ):
                print("ready", flush=True)
                try:
                    handle = await client.start_workflow(
                        TemporalAgent.run, [url, count, keyed, local], id=label, task_queue=queue
                    )
                except WorkflowAlreadyStartedError:
                    handle = client.get_workflow_handle(label)
                return await handle.result()

    return asyncio.run(main())


def temporal_local(*args):
    return temporal(*args, local=True)


def restate_endpoint(_label, _count, url, _state, _keyed):
    """Serve the workflow. The harness registers it, invokes it and waits for the output."""
    import hypercorn.asyncio
    import hypercorn.config
    import restate

    agent = restate.Workflow("agent")

    @agent.main()
    async def run(ctx: restate.WorkflowContext, request: dict) -> list:
        effects = []
        for i in range(request["count"]):
            key = f"{ctx.key()}-{i}" if request["keyed"] else None
            options = restate.RunOptions(initial_retry_interval=RETRY)
            effects.append(
                await ctx.run_typed("charge", send, options, request["url"], body(ctx.key(), i), key)
            )
        return effects

    config = hypercorn.config.Config()
    config.bind = ["{}:{}".format(*RESTATE_ENDPOINT)]
    config.loglevel = "WARNING"
    print("ready", flush=True)
    asyncio.run(hypercorn.asyncio.serve(restate.app([agent]), config))


def cassette_guest_standby(*args):
    return cassette_guest(*args, standby=True)


SYSTEMS = {
    "cassette-guest-standby": cassette_guest_standby,
    "temporal-standby": temporal,
    "raw": raw,
    "cassette-host": cassette_host,
    "cassette-guest": cassette_guest,
    "dbos": dbos,
    "temporal": temporal,
    "temporal-local": temporal_local,
    "restate": restate_endpoint,
}

if __name__ == "__main__":
    system, label, count, url, state, keyed = sys.argv[1:7]
    result = SYSTEMS[system](label, int(count), url, state, keyed == "1")
    from python_world import footprint

    print(json.dumps(result), flush=True)
    print(json.dumps(footprint()), flush=True)
