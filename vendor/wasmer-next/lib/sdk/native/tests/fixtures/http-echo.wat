;; Read an address from the input (a port in network order and an IPv4 address: six
;; bytes), listen on it, write the port the listener has to the output (two bytes, network
;; order), and serve one connection after another as an HTTP server: read a request, answer
;; 200 with the request as the body (its head, and its body after it), and close the
;; connection, which is where the response's body ends. A request has the body its
;; `content-length` line gives it, written in lower case, and a request of more than 32 KiB
;; is answered with what was read of it. Exits with the errno of the call that failed.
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
  ;; What every request is answered with, before its own head.
  (data (i32.const 256) "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nX-Guest: http-echo\r\n\r\n")
  ;; The line a request says its body's length with.
  (data (i32.const 512) "\r\ncontent-length: ")
  (func $check (param $value i32) (result i32)
    (if (i32.lt_s (local.get $value) (i32.const 0))
      (then (call $exit (i32.sub (i32.const 0) (local.get $value))) unreachable))
    (local.get $value))
  ;; Writes all of it, or as much as the peer takes.
  (func $send (param $fd i32) (param $from i32) (param $length i32)
    (local $wrote i32)
    (block $sent
      (loop $more
        (br_if $sent (i32.eqz (local.get $length)))
        (local.set $wrote
          (call $write (local.get $fd) (local.get $from) (local.get $length)))
        (br_if $sent (i32.le_s (local.get $wrote) (i32.const 0)))
        (local.set $from (i32.add (local.get $from) (local.get $wrote)))
        (local.set $length (i32.sub (local.get $length) (local.get $wrote)))
        (br $more))))
  ;; Where the head ends in the `$done` bytes read of a request, after its empty line
  ;; (CR LF CR LF). 0 while the line was not read.
  (func $head_end (param $done i32) (result i32)
    (local $at i32)
    (block $none
      (loop $next
        (br_if $none (i32.gt_u (i32.add (local.get $at) (i32.const 4)) (local.get $done)))
        (if (i32.eq
              (i32.load align=1 (i32.add (i32.const 4096) (local.get $at)))
              (i32.const 0x0a0d0a0d))
          (then (return (i32.add (local.get $at) (i32.const 4)))))
        (local.set $at (i32.add (local.get $at) (i32.const 1)))
        (br $next)))
    (i32.const 0))
  ;; The length that a head of `$end` bytes gives its body. 0 when it gives none.
  (func $body_length (param $end i32) (result i32)
    (local $at i32) (local $same i32) (local $digit i32) (local $length i32)
    (block $none
      (loop $next
        (br_if $none (i32.gt_u (i32.add (local.get $at) (i32.const 18)) (local.get $end)))
        (local.set $same (i32.const 0))
        (block $differs
          (loop $byte
            (br_if $differs
              (i32.ne
                (i32.load8_u
                  (i32.add (i32.const 4096) (i32.add (local.get $at) (local.get $same))))
                (i32.load8_u (i32.add (i32.const 512) (local.get $same)))))
            (local.set $same (i32.add (local.get $same) (i32.const 1)))
            (br_if $byte (i32.lt_u (local.get $same) (i32.const 18)))))
        (if (i32.eq (local.get $same) (i32.const 18))
          (then
            (local.set $at (i32.add (local.get $at) (i32.const 18)))
            (block $ended
              (loop $digits
                (local.set $digit
                  (i32.sub
                    (i32.load8_u (i32.add (i32.const 4096) (local.get $at)))
                    (i32.const 48)))
                (br_if $ended (i32.gt_u (local.get $digit) (i32.const 9)))
                (local.set $length
                  (i32.add (i32.mul (local.get $length) (i32.const 10)) (local.get $digit)))
                (local.set $at (i32.add (local.get $at) (i32.const 1)))
                (br $digits)))
            (return (local.get $length))))
        (local.set $at (i32.add (local.get $at) (i32.const 1)))
        (br $next)))
    (i32.const 0))
  (func (export "_start")
    (local $fd i32) (local $conn i32) (local $count i32) (local $done i32)
    (local $end i32) (local $need i32)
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
      (local.set $done (i32.const 0))
      (local.set $end (i32.const 0))
      (block $request
        (loop $more
          (local.set $count
            (call $read (local.get $conn)
              (i32.add (i32.const 4096) (local.get $done))
              (i32.sub (i32.const 32768) (local.get $done))))
          ;; The end of what the peer sends, or a reset.
          (br_if $request (i32.le_s (local.get $count) (i32.const 0)))
          (local.set $done (i32.add (local.get $done) (local.get $count)))
          ;; Once the head is whole it says how much more the request is.
          (if (i32.eqz (local.get $end))
            (then
              (local.set $end (call $head_end (local.get $done)))
              (local.set $need
                (i32.add (local.get $end) (call $body_length (local.get $end))))))
          (br_if $request
            (i32.and
              (i32.ne (local.get $end) (i32.const 0))
              (i32.ge_u (local.get $done) (local.get $need))))
          (br_if $request (i32.ge_u (local.get $done) (i32.const 32768)))
          (br $more)))
      (call $send (local.get $conn) (i32.const 256) (i32.const 65))
      (call $send (local.get $conn) (i32.const 4096) (local.get $done))
      (drop (call $close (local.get $conn)))
      (br $serve))
    unreachable))
