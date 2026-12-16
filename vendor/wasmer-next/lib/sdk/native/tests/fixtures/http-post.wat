;; Ask the machine's DNS server (10.0.2.3) for `api.local`, connect to the address it
;; answers with on port 80, send a POST and copy the response to the output. Exits with 0,
;; with the DNS answer's code when that is not 0, or with the errno of the call that failed.
(module
  (import "wasixv2" "socket" (func $socket (param i32 i32 i32) (result i32)))
  (import "wasixv2" "connect" (func $connect (param i32 i32 i32) (result i32)))
  (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
  (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
  (import "wasixv2" "sendto" (func $sendto (param i32 i32 i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "recvfrom" (func $recvfrom (param i32 i32 i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "exit_group" (func $exit (param i32)))
  (memory (export "memory") 1)
  ;; sockaddr_in for 10.0.2.3:53
  (data (i32.const 16) "\02\00\00\35\0a\00\02\03\00\00\00\00\00\00\00\00")
  ;; An A query for api.local: 27 bytes.
  (data (i32.const 64) "\12\34\01\00\00\01\00\00\00\00\00\00\03api\05local\00\00\01\00\01")
  ;; sockaddr_in for port 80 of the address the answer gives.
  (data (i32.const 1100) "\02\00\00\50")
  ;; The request: 87 bytes.
  (data (i32.const 2048) "POST /echo?x=1 HTTP/1.1\0d\0aHost: api.local\0d\0aContent-Length: 5\0d\0aConnection: close\0d\0a\0d\0ahello")
  (func $check (param $value i32) (result i32)
    (if (i32.lt_s (local.get $value) (i32.const 0))
      (then (call $exit (i32.sub (i32.const 0) (local.get $value))) unreachable))
    (local.get $value))
  (func (export "_start")
    (local $udp i32) (local $tcp i32) (local $answer i32) (local $count i32)
    (local.set $udp (call $check (call $socket (i32.const 2) (i32.const 2) (i32.const 0))))
    (drop (call $check
      (call $sendto (local.get $udp) (i32.const 64) (i32.const 27)
        (i32.const 0) (i32.const 16) (i32.const 16))))
    (i32.store (i32.const 1024) (i32.const 16))
    (local.set $answer
      (call $check
        (call $recvfrom (local.get $udp) (i32.const 512) (i32.const 512)
          (i32.const 0) (i32.const 1032) (i32.const 1024))))
    (if (i32.and (i32.load8_u (i32.const 515)) (i32.const 15))
      (then
        (call $exit (i32.and (i32.load8_u (i32.const 515)) (i32.const 15)))
        unreachable))
    ;; One A record ends the answer: its last four bytes are the address.
    (i32.store (i32.const 1104) (i32.load (i32.add (i32.const 508) (local.get $answer))))
    (local.set $tcp (call $check (call $socket (i32.const 2) (i32.const 1) (i32.const 0))))
    (drop (call $check (call $connect (local.get $tcp) (i32.const 1100) (i32.const 16))))
    (drop (call $check (call $write (local.get $tcp) (i32.const 2048) (i32.const 87))))
    (block $done
      (loop $more
        (local.set $count
          (call $check (call $read (local.get $tcp) (i32.const 4096) (i32.const 4096))))
        (br_if $done (i32.eqz (local.get $count)))
        (drop (call $check (call $write (i32.const 1) (i32.const 4096) (local.get $count))))
        (br $more)))
    (call $exit (i32.const 0))
    unreachable))
