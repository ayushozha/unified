;; Only these two exports are passed to clients. Memory stays private.
;; Layout in one fixed page: write cursor at 0, capacity at 8, read cursor at 64,
;; then 24-byte (sequence, id, value) slots starting at 128.
(module
  (import "channel" "buffer" (memory 1 1 shared))

  (func $capacity (result i64)
    (i64.atomic.load (i32.const 8)))

  (func $slot (param $pos i64) (result i32)
    (i32.add (i32.const 128)
      (i32.mul (i32.const 24)
        (i32.wrap_i64 (i64.and (local.get $pos)
          (i64.sub (call $capacity) (i64.const 1)))))))

  (func (export "push") (param $id i64) (param $value i64) (result i32)
    (local $pos i64) (local $cell i32) (local $next i64)
    (local.set $pos (i64.atomic.load (i32.const 0)))
    (local.set $cell (call $slot (local.get $pos)))
    (if (i64.ne (i64.atomic.load (local.get $cell)) (local.get $pos))
      (then (return (i32.const 0))))
    (local.set $next (i64.add (local.get $pos) (i64.const 1)))
    (if (i64.ne (i64.atomic.rmw.cmpxchg (i32.const 0) (local.get $pos) (local.get $next)) (local.get $pos))
      (then (return (i32.const 0))))
    ;; This producer owns the cell until the new sequence is visible.
    (i64.atomic.store offset=8 (local.get $cell) (local.get $id))
    (i64.atomic.store offset=16 (local.get $cell) (local.get $value))
    (i64.atomic.store (local.get $cell) (local.get $next))
    (i32.const 1))

  (func (export "pop") (result i32 i64 i64)
    (local $pos i64) (local $cell i32) (local $next i64)
    (local $id i64) (local $value i64)
    (local.set $pos (i64.atomic.load (i32.const 64)))
    (local.set $cell (call $slot (local.get $pos)))
    (local.set $next (i64.add (local.get $pos) (i64.const 1)))
    (if (i64.ne (i64.atomic.load (local.get $cell)) (local.get $next))
      (then (return (i32.const 0) (i64.const 0) (i64.const 0))))
    (if (i64.ne (i64.atomic.rmw.cmpxchg (i32.const 64) (local.get $pos) (local.get $next)) (local.get $pos))
      (then (return (i32.const 0) (i64.const 0) (i64.const 0))))
    (local.set $id (i64.atomic.load offset=8 (local.get $cell)))
    (local.set $value (i64.atomic.load offset=16 (local.get $cell)))
    ;; Return ownership for the next lap only after both fields are read.
    (i64.atomic.store (local.get $cell) (i64.add (local.get $pos) (call $capacity)))
    (i32.const 1) (local.get $id) (local.get $value))
)
