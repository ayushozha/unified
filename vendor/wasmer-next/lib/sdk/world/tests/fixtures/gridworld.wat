;; A small seeded grid world. The agent starts at cell 0 of an 8 by 8 grid and
;; looks for cell 63. The seed places the holes and decides when a move slips.
;; Actions: 0 up, 1 right, 2 down, 3 left. The observation is the cell.
(module
  (memory (export "memory") 1 1)
  ;; 0..64: one byte per cell, 1 for a hole. 64..320: visits per cell.
  (global $rng (mut i64) (i64.const 0))
  (global $cell (mut i32) (i32.const 0))
  (global $steps (mut i32) (i32.const 0))

  ;; splitmix64
  (func $random (result i64)
    (local $z i64)
    (global.set $rng (i64.add (global.get $rng) (i64.const 0x9e3779b97f4a7c15)))
    (local.set $z (global.get $rng))
    (local.set $z (i64.mul
      (i64.xor (local.get $z) (i64.shr_u (local.get $z) (i64.const 30)))
      (i64.const 0xbf58476d1ce4e5b9)))
    (local.set $z (i64.mul
      (i64.xor (local.get $z) (i64.shr_u (local.get $z) (i64.const 27)))
      (i64.const 0x94d049bb133111eb)))
    (i64.xor (local.get $z) (i64.shr_u (local.get $z) (i64.const 31))))

  (func (export "reset") (param $seed i64) (result i32)
    (local $i i32)
    (global.set $rng (local.get $seed))
    (local.set $i (i32.const 1))
    (loop $place
      (i32.store8 (local.get $i)
        (i64.eqz (i64.and (call $random) (i64.const 31))))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br_if $place (i32.lt_u (local.get $i) (i32.const 63))))
    (global.get $cell))

  (func (export "step") (param $action i32) (result i32 f64 i32 i32)
    (local $random i32) (local $x i32) (local $y i32) (local $at i32) (local $ended i32)
    (if (i32.gt_u (local.get $action) (i32.const 3)) (then unreachable))
    ;; One move in eight goes in a random direction.
    (local.set $random (i32.wrap_i64 (call $random)))
    (if (i32.eqz (i32.and (local.get $random) (i32.const 7)))
      (then (local.set $action
        (i32.and (i32.shr_u (local.get $random) (i32.const 3)) (i32.const 3)))))
    (local.set $x (i32.and (global.get $cell) (i32.const 7)))
    (local.set $y (i32.shr_u (global.get $cell) (i32.const 3)))
    (if (i32.eq (local.get $action) (i32.const 0))
      (then (local.set $y (i32.sub (local.get $y) (i32.ne (local.get $y) (i32.const 0))))))
    (if (i32.eq (local.get $action) (i32.const 1))
      (then (local.set $x (i32.add (local.get $x) (i32.ne (local.get $x) (i32.const 7))))))
    (if (i32.eq (local.get $action) (i32.const 2))
      (then (local.set $y (i32.add (local.get $y) (i32.ne (local.get $y) (i32.const 7))))))
    (if (i32.eq (local.get $action) (i32.const 3))
      (then (local.set $x (i32.sub (local.get $x) (i32.ne (local.get $x) (i32.const 0))))))
    (global.set $cell
      (i32.or (i32.shl (local.get $y) (i32.const 3)) (local.get $x)))
    (local.set $at
      (i32.add (i32.const 64) (i32.shl (global.get $cell) (i32.const 2))))
    (i32.store (local.get $at)
      (i32.add (i32.load (local.get $at)) (i32.const 1)))
    (global.set $steps (i32.add (global.get $steps) (i32.const 1)))
    (local.set $ended (i32.or
      (i32.load8_u (global.get $cell))
      (i32.eq (global.get $cell) (i32.const 63))))
    (global.get $cell)
    (if (result f64) (i32.eq (global.get $cell) (i32.const 63))
      (then (f64.const 1))
      (else (select (f64.const -1) (f64.const -0.01)
        (i32.load8_u (global.get $cell)))))
    (local.get $ended)
    (i32.and (i32.eqz (local.get $ended))
      (i32.eq (global.get $steps) (i32.const 128)))))
