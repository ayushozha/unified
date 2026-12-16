"""Measure Bash and dash on the same four-stage WASIX pipeline."""

from measure import save
from wasix_shell import COUNT, run

if __name__ == "__main__":
    before = run("bash")
    after = run("dash")
    save(
        "LNG-23b",
        __file__,
        before,
        after,
        [
            {
                "name": "Shell parity",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Each shell produced {COUNT + 1} independently checked numeric results.",
            }
        ],
        "Run the same pipeline in Bash then dash. Each starts in a new host process with both packages. "
        "Use the prepared WASMER_RL_WHEELS cache. Sample physical memory and RSS every ten actions. "
        "Omit cold launches from warm percentiles. Shared disk caches may influence startup. "
        "Compression is unmeasured.",
        capability="LNG-23",
    )
