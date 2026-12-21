# SEC-17a · Tell the network policy which transport a guest uses

`NetworkPolicy` gains `allows_transport` (TCP or UDP), `allows_netlink` and `allows_packet`, all with defaults that keep today's answers. Namespace admission passes the transport, and the kernel asks the policy before it creates netlink or packet sockets. Raw IP, ICMP, SCTP and vsock stay refused whenever a policy is installed.

[Measured results](../../records/SEC-17a/02-experiment-and-benchmark.json). Admission cost is one extra virtual call; TCP and UDP connect admission did not change beyond round-to-round noise.
