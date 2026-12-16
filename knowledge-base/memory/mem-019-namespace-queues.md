# CHK-17a · Rewind virtual machine socket queues

The switch routes machine peers through the namespace socket tables. Capture both directions of each `Conn` once. Keep the unread urgent mark, pending write buffer, error state and shutdown bits together. For UDP keep pending sends, queued datagrams, sender, metadata, byte charges and error quotes. An unconnected wildcard sender can be bound to `0.0.0.0` while the received datagram has the routed source address and that same port.

`NamespaceQueues` requires the same paused namespace group, bindings, options and accepted connections. Missing peers, duplicate namespaces and rebound sockets must fail before changing anything. A weak reference protects identity without retaining an active endpoint. The [two-machine trial](../../records/CHK-17a/02-experiment-and-benchmark.json) and the 1,024-machine test cover namespace traffic only.
