;; Read an address from the input (a port in network order and an IPv4 address: six
;; bytes), listen on it, write the port the listener has to the output (two bytes, network
;; order), and serve one connection after another: what a connection sends is sent back
;; until it ends. Exits with the errno of the call that failed.
(module
  (import "wasixv2" "socket" (func $socket (param i32 i32 i32) (result i32)))
  (import "wasixv2" "bind" (func $bind (param i32 i32 i32) (result i32)))
  (import "wasixv2" "listen" (func $listen (param i32 i32) (result i32)))
  (import "wasixv2" "accept" (func $accept (param i32 i32 i32) (result i32)))
  (import "wasixv2" "getsockname" (func $getsockname (param i32 i32 i32) (result i32)))
  (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
  (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
  (import "wasixv2" "close" (func $close (param i32) (result i32)))
  (import "wasixv2" "exit_group" (func $exit (param i32)))
  (memory (export "memory") 1)
  ;; sockaddr_in: the family is here, the port and the address come from the input.
  (data (i32.const 16) "\02\00")
  (func $check (param $value i32) (result i32)
    (if (i32.lt_s (local.get $value) (i32.const 0))
      (then (call $exit (i32.sub (i32.const 0) (local.get $value))) unreachable))
    (local.get $value))
  (func (export "_start")
    (local $fd i32) (local $conn i32) (local $count i32) (local $done i32) (local $wrote i32)
    (block $read
      (loop $more
        (br_if $read (i32.ge_u (local.get $done) (i32.const 6)))
        (local.set $count
          (call $check
            (call $read (i32.const 0)
              (i32.add (i32.const 18) (local.get $done))
              (i32.sub (i32.const 6) (local.get $done)))))
        ;; The input ended before the address did: EINVAL.
        (if (i32.eqz (local.get $count)) (then (call $exit (i32.const 22)) unreachable))
        (local.set $done (i32.add (local.get $done) (local.get $count)))
        (br $more)))
    (local.set $fd (call $check (call $socket (i32.const 2) (i32.const 1) (i32.const 0))))
    (drop (call $check (call $bind (local.get $fd) (i32.const 16) (i32.const 16))))
    (drop (call $check (call $listen (local.get $fd) (i32.const 8))))
    (i32.store (i32.const 128) (i32.const 16))
    (drop (call $check (call $getsockname (local.get $fd) (i32.const 80) (i32.const 128))))
    (drop (call $check (call $write (i32.const 1) (i32.const 82) (i32.const 2))))
    (loop $serve
      (local.set $conn
        (call $check (call $accept (local.get $fd) (i32.const 0) (i32.const 0))))
      (block $ended
        (loop $echo
          (local.set $count (call $read (local.get $conn) (i32.const 4096) (i32.const 4096)))
          ;; The end of what the peer sends, or a reset.
          (br_if $ended (i32.le_s (local.get $count) (i32.const 0)))
          (local.set $done (i32.const 0))
          (block $sent
            (loop $send
              (br_if $sent (i32.ge_u (local.get $done) (local.get $count)))
              (local.set $wrote
                (call $write (local.get $conn)
                  (i32.add (i32.const 4096) (local.get $done))
                  (i32.sub (local.get $count) (local.get $done))))
              (br_if $ended (i32.le_s (local.get $wrote) (i32.const 0)))
              (local.set $done (i32.add (local.get $done) (local.get $wrote)))
              (br $send)))
          (br $echo)))
      (drop (call $close (local.get $conn)))
      (br $serve))
    unreachable))
