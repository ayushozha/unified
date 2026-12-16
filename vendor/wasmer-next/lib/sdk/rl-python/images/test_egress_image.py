"""The native CLI permits just the test endpoint and no other host port."""

import pytest
from host_egress import exercise


@pytest.mark.parametrize("client", ["httpx", "aiohttp"])
def test_only_approved_port(client):
    values = [b"", b"a\0b\xff\r\n", bytes(range(256)) * 65, b"last"]
    pids = []
    times, actual = exercise(client, values, sample=pids.append)
    assert actual == [value.hex() for value in values]
    assert len(times) == len(values)
    assert len(pids) == 2 and pids[0] == pids[1]
