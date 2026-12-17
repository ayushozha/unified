;; ENG-19 guest: a bump allocator plus SIMD f64 kernels over guest memory.
;; Addresses are unsigned i32; the memory may grow to 4 GiB.
(module
  (memory (export "memory") 1 65536)
  (global $top (mut i32) (i32.const 65536))

  ;; Reserve n bytes aligned to `align` (a power of two). Returns -1 on failure.
  (func (export "alloc") (param $n i32) (param $align i32) (result i32)
    (local $p i32) (local $end i64) (local $need i64) (local $have i64)
    (local.set $p
      (i32.and
        (i32.add (global.get $top) (i32.sub (local.get $align) (i32.const 1)))
        (i32.sub (i32.const 0) (local.get $align))))
    (local.set $end (i64.add (i64.extend_i32_u (local.get $p)) (i64.extend_i32_u (local.get $n))))
    (if (i64.gt_u (local.get $end) (i64.const 4294901760)) (then (return (i32.const -1))))
    (local.set $need (i64.shr_u (i64.add (local.get $end) (i64.const 65535)) (i64.const 16)))
    (local.set $have (i64.extend_i32_u (memory.size)))
    (if (i64.gt_u (local.get $need) (local.get $have))
      (then
        (if (i32.eq (memory.grow (i32.wrap_i64 (i64.sub (local.get $need) (local.get $have))))
                    (i32.const -1))
          (then (return (i32.const -1))))))
    (global.set $top (i32.wrap_i64 (local.get $end)))
    (local.get $p))

  ;; Sum n f64 values at p with eight SIMD lanes, then a scalar tail.
  (func (export "sum_f64") (param $p i32) (param $n i32) (result f64)
    (local $a v128) (local $b v128) (local $c v128) (local $d v128)
    (local $end i32) (local $s f64)
    (local.set $end (i32.add (local.get $p) (i32.shl (i32.and (local.get $n) (i32.const -8)) (i32.const 3))))
    (block $done
      (loop $body
        (br_if $done (i32.ge_u (local.get $p) (local.get $end)))
        (local.set $a (f64x2.add (local.get $a) (v128.load offset=0 (local.get $p))))
        (local.set $b (f64x2.add (local.get $b) (v128.load offset=16 (local.get $p))))
        (local.set $c (f64x2.add (local.get $c) (v128.load offset=32 (local.get $p))))
        (local.set $d (f64x2.add (local.get $d) (v128.load offset=48 (local.get $p))))
        (local.set $p (i32.add (local.get $p) (i32.const 64)))
        (br $body)))
    (local.set $a (f64x2.add (f64x2.add (local.get $a) (local.get $b)) (f64x2.add (local.get $c) (local.get $d))))
    (local.set $s (f64.add (f64x2.extract_lane 0 (local.get $a)) (f64x2.extract_lane 1 (local.get $a))))
    (local.set $n (i32.and (local.get $n) (i32.const 7)))
    (block $tail_done
      (loop $tail
        (br_if $tail_done (i32.eqz (local.get $n)))
        (local.set $s (f64.add (local.get $s) (f64.load (local.get $p))))
        (local.set $p (i32.add (local.get $p) (i32.const 8)))
        (local.set $n (i32.sub (local.get $n) (i32.const 1)))
        (br $tail)))
    (local.get $s))

  ;; dst[i] = src[i] * k for n values (n a multiple of 2).
  (func (export "scale_f64") (param $src i32) (param $dst i32) (param $n i32) (param $k f64)
    (local $kk v128) (local $end i32)
    (local.set $kk (f64x2.splat (local.get $k)))
    (local.set $end (i32.add (local.get $src) (i32.shl (local.get $n) (i32.const 3))))
    (block $done
      (loop $body
        (br_if $done (i32.ge_u (local.get $src) (local.get $end)))
        (v128.store (local.get $dst) (f64x2.mul (v128.load (local.get $src)) (local.get $kk)))
        (local.set $src (i32.add (local.get $src) (i32.const 16)))
        (local.set $dst (i32.add (local.get $dst) (i32.const 16)))
        (br $body))))
)
