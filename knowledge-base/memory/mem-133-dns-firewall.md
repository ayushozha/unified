# SEC-20a · Resolve names only through the namespace

`ScopePolicy` refuses DNS, DoT, mDNS and LLMNR ports except on the namespace DNS servers (technique `direct-dns` lifts it), well-known public resolver addresses unless a single-address CIDR names them, and DoH or DoT names unless an exact host rule names them. Answers for allowed names are pinned only if public or covered by `allowCidrs`; private, loopback and blocked answers are `rebinding_refused`. Mapped IPv6 CIDRs now take a prefix in IPv6 bits (`::ffff:a.b.c.d/128`).

[Measured results](../../records/SEC-20a/02-experiment-and-benchmark.json).
