"""Record a real virtual TCP and UDP conversation and replay with no sockets."""

import hashlib

from measure import compare_replay, save

N = 8192


if __name__ == "__main__":
    oracle = hashlib.sha256()
    for i in range(N + 1):
        oracle.update(f"GET /{i:08x} HTTP/1.1\r\nHost: service\r\n\r\n".encode())
        oracle.update(i.to_bytes(8, "little"))
    result = compare_replay("tests::net::switch::measure_socket_replay", N, 4 * (N + 1), oracle.hexdigest())
    save("DET-08", __file__, *result,
         "Each live run records one TCP and one UDP send and receive per step on a pair of switch-connected "
         "WLK kernels. A fresh process replays all four operations without constructing a network or socket. "
         "Setup includes live connection establishment or tape loading, validation and decoding. Latency "
         "includes peer and payload checks. Throughput includes output hashing. File writes are outside the "
         "timed loop. Five sequential trials per mode. Memory is sampled before setup and after warm transfers. "
         "Compression is not tracked.")
