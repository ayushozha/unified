"""Compare HTTPX reconnects with one reused TLS connection on guest loopback."""

import os

from measure import save
from wasix_trials import IMAGES, trial

COUNT = 33
GUEST = (IMAGES / "guest_clients.py").read_text().split('if __name__ == "__main__":')[0]
LOOP = """
from time import perf_counter_ns

async def measure():
    inputs = json.load(sys.stdin)
    answers, samples, connections = [], [], set()
    async with server(inputs["identity"]) as (port,cert):
        context = ssl.create_default_context(cafile=cert)
        headers = {"connection":"keep-alive" if reuse else "close"}
        url = f"https://{HOST}:{port}/echo"
        async with httpx.AsyncClient(verify=context,trust_env=False,timeout=TIMEOUT) as client:
            for i in range(inputs["count"]):
                data = i.to_bytes(4,"big") + bytes(range(256))
                start = perf_counter_ns()
                reply = await client.post(url,content=data,headers=headers)
                samples.append(perf_counter_ns()-start)
                reply.raise_for_status()
                session = reply.extensions["network_stream"].get_extra_info("ssl_object")
                if session is None:
                    raise ValueError("missing TLS session")
                connections.add(session)
                answers.append(reply.content.hex())
    if len(connections) != (1 if reuse else inputs["count"]):
        raise ValueError(f"unexpected TLS connection count {len(connections)}")
    print(json.dumps([samples,answers]))

asyncio.run(asyncio.wait_for(measure(),TIMEOUT*5))
"""


if __name__ == "__main__":
    from tls_fixture import payload
    from wasix_image import python_image

    expected = [(i.to_bytes(4, "big") + bytes(range(256))).hex() for i in range(COUNT)]
    data = payload(count=COUNT)
    with python_image(
        "clients", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"], loopback=True
    ) as run:
        before, after = [
            trial(run, GUEST + f"\nreuse = {reuse}\n" + LOOP, data, expected) for reuse in (False, True)
        ]
    save(
        "LNG-20a",
        __file__,
        before,
        after,
        [
            {
                "name": "TLS connection count and payload verification",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Verified {COUNT} connections and one reused connection, each mode echoing {COUNT} distinct bodies.",
            }
        ],
        f"Time {COUNT} HTTPX POST requests of 260 bytes over authenticated guest loopback in each mode. "
        "The server uses a fresh test certificate. Retain SSL objects to count connections. "
        "Exclude setup and the first request from warm timings. The host keeps caches after guest exit. "
        "Compression and peak memory were not measured. This does not time host egress.",
        capability="LNG-20",
    )
