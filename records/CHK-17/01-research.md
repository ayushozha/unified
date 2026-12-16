# CHK-17 · Include direct switch traffic in network checkpoints

On main 81d8d915, wlk-vnet-switch reserved a name. DET-07 added the real
switch. In vendor/wasmer-next/wlk/crates/vnet-switch/src/lib.rs,
Switch::network (151) registers weak Net handles. SwitchBackend::connect
(304) puts only a weak source-port lease in PortState. stream.rs::Stream::new
(38) creates two MemoryStreams and transfers one to InboundSink::incoming.
datagram.rs::Datagram::incoming (46) uses an independent queue and byte
charge. attach (166) discards the prior queue. errors.rs::DatagramErrors
in wlk-vnet holds quoted errors outside that charge.

CHK-17a covers accepted, machine-to-machine TCP and namespace UDP only.
A checkpoint of just the port tables loses direct backend traffic. Keeping
an Arc to a live stream in the image would delay close and port reuse. Use
weak identities for every port, publication and direct link. Approve a
remote TCP transport only when its exact owner is a member of this switch.
Use the existing bounded Conn copy for the pair. Reject in-progress connects
and invalidated UDP attachments. Capture direct datagrams and quoted errors
against the same aggregate budget. Preflight the entire topology before
any writes. Delay notifications until all queues are installed.

Test explicit clients against real guest listeners, bidirectional held
traffic, datagram truncation, disconnection or reattachment to the same
address, socket lifetime and failed restore with other queued bytes intact.
Measure restoring a mixture of direct and namespace traffic versus sending
again. Recheck the public network documentation with warnings denied.
The previous strict build exposed private-module links in vnet/src/icmp.rs
and ports.rs. Describe their public behavior directly. No host socket, packet
stack, FFI change, automatic background work or cross-process image is planned.
