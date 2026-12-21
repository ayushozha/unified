# SEC-17b · Hold guest networking to an approved pentest scope

`wlk_policy::scope::ScopePolicy` is a `NetworkPolicy` built from the exact approved JSON bytes and their SHA-256. It refuses non-objects and unknown or duplicate keys, rechecks the time window on every call, judges IPv4 carried in IPv6 as IPv4, and hard-blocks metadata, link-local, multicast, IPv6 transition prefixes and host aliases. Host rules admit only DNS-pinned addresses, deny rules win, and UDP, listen, netlink and packet capture need techniques. Every refusal is a structured `Denial` event.

[Measured results](../../records/SEC-17b/02-experiment-and-benchmark.json). A decision costs 129 ns at p50 with 5 rules and under 2 µs with 2,002 rules; the allow-all hook costs 78 ns.
