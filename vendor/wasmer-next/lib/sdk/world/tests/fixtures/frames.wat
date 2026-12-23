;; A gym that publishes observation frames (wlk-observation-frames).
;; The reset seed picks the content. Payload words count up from step + action.
(module
  (memory (export "memory") 1 128)
  ;; A red and a blue pixel in a 70-byte PNG file.
  (data (i32.const 4096) "\89\50\4e\47\0d\0a\1a\0a\00\00\00\0d\49\48\44\52\00\00\00\02\00\00\00\01\08\02\00\00\00\7b\40\e8\dd\00\00\00\0d\49\44\41\54\78\da\63\f8\cf\00\04\ff\01\07\00\01\ff\3d\7d\8c\49\00\00\00\00\49\45\4e\44\ae\42\60\82")
  (global $kind (mut i32) (i32.const 0))
  (global $step (mut i64) (i64.const 0))

  ;; Write the header at 1024. Trailing dimensions are zero when unused.
  (func $describe (param $type i64) (param $dims i64) (param $rate i64) (param $offset i64)
    (param $len i64) (param $a i64) (param $b i64) (param $c i64)
    (i64.store (i32.const 1024) (i64.const 0x00a0000146424f57)) ;; WOBF, version 1, 160 bytes
    (i64.store (i32.const 1032) (local.get $type))
    (i64.store (i32.const 1040) (local.get $dims))
    (i64.store (i32.const 1048) (local.get $rate))
    (i64.store (i32.const 1072) (local.get $offset))
    (i64.store (i32.const 1080) (local.get $len))
    (i64.store (i32.const 1088) (local.get $a))
    (i64.store (i32.const 1096) (local.get $b))
    (i64.store (i32.const 1104) (local.get $c))
    (i64.store (i32.const 1136)
      (select (i64.const 1)
        (i64.mul (local.get $b) (select (local.get $c) (i64.const 1) (i64.ne (local.get $c) (i64.const 0))))
        (i64.eqz (local.get $b))))
    (i64.store (i32.const 1144)
      (select (local.get $c) (i64.extend_i32_u (i64.ne (local.get $b) (i64.const 0)))
        (i64.ne (local.get $c) (i64.const 0))))
    (i64.store (i32.const 1152) (i64.extend_i32_u (i64.ne (local.get $c) (i64.const 0)))))

  (func $render (param $first i32)
    (local $at i32) (local $end i32) (local $words v128)
    (i64.store (i32.const 1056) (global.get $step))
    (i64.store (i32.const 1064) (i64.mul (global.get $step) (i64.const 16666667)))
    (if (i32.eq (global.get $kind) (i32.const 5)) (then (return)))
    (local.set $at (i32.const 65536))
    (local.set $end (i32.add (local.get $at) (i32.wrap_i64 (i64.load (i32.const 1080)))))
    (local.set $words (i32x4.add (i32x4.splat (local.get $first)) (v128.const i32x4 0 1 2 3)))
    (loop $next
      (v128.store (local.get $at)
        (select (f32x4.convert_i32x4_s (local.get $words)) (local.get $words)
          (i32.eq (global.get $kind) (i32.const 4))))
      (local.set $words (i32x4.add (local.get $words) (i32x4.splat (i32.const 4))))
      (br_if $next (i32.lt_u (local.tee $at (i32.add (local.get $at) (i32.const 16))) (local.get $end)))))

  (func (export "reset") (param $seed i64) (result i32)
    (local $pages i32)
    (global.set $kind (i32.wrap_i64 (local.get $seed)))
    (global.set $step (i64.const 0))
    (block $done
      (block $png (block $chart (block $audio (block $hd (block $rgb (block $atari
        (br_table $atari $rgb $hd $audio $chart $png (global.get $kind)))
        ;; 0: four stacked 84x84 u8 screens
        (call $describe (i64.const 0x0001080100010001) (i64.const 3) (i64.const 0) (i64.const 65536)
          (i64.const 28224) (i64.const 84) (i64.const 84) (i64.const 4)) (br $done))
        ;; 1: 224x224 RGB
        (call $describe (i64.const 0x0001080102010001) (i64.const 3) (i64.const 0) (i64.const 65536)
          (i64.const 150528) (i64.const 224) (i64.const 224) (i64.const 3)) (br $done))
        ;; 2: 1080p RGB
        (call $describe (i64.const 0x0001080102010001) (i64.const 3) (i64.const 0) (i64.const 65536)
          (i64.const 6220800) (i64.const 1080) (i64.const 1920) (i64.const 3)) (br $done))
        ;; 3: one second of 48 kHz stereo i16
        (call $describe (i64.const 0x0001100000030002) (i64.const 2) (i64.const 48000) (i64.const 65536)
          (i64.const 192000) (i64.const 48000) (i64.const 2) (i64.const 0)) (br $done))
        ;; 4: four f32 chart series with 256 points
        (call $describe (i64.const 0x0001200200000003) (i64.const 2) (i64.const 0) (i64.const 65536)
          (i64.const 4096) (i64.const 4) (i64.const 256) (i64.const 0)) (br $done))
      ;; 5: the PNG file
      (call $describe (i64.const 0x0001080100000101) (i64.const 1) (i64.const 0) (i64.const 4096)
        (i64.const 70) (i64.const 70) (i64.const 0) (i64.const 0)))
    (local.set $pages (i32.shr_u
      (i32.add (i32.wrap_i64 (i64.load (i32.const 1080))) (i32.const 131071)) (i32.const 16)))
    (if (i32.gt_u (local.get $pages) (memory.size))
      (then (drop (memory.grow (i32.sub (local.get $pages) (memory.size))))))
    (call $render (i32.const 0))
    (i32.const 1024))

  ;; Action -1 traps after painting. Action -2 returns an address above 2 GiB.
  (func (export "step") (param $action i32) (result i32 f64 i32 i32)
    (global.set $step (i64.add (global.get $step) (i64.const 1)))
    (call $render (i32.add (i32.wrap_i64 (global.get $step)) (local.get $action)))
    (if (i32.eq (local.get $action) (i32.const -1)) (then unreachable))
    (select (i32.const -160) (i32.const 1024) (i32.eq (local.get $action) (i32.const -2)))
    (f64.const 1) (i32.const 0) (i32.const 0))

  ;; Let a test corrupt the header from inside the guest.
  (func (export "poke") (param $at i32) (param $value i64)
    (i64.store (local.get $at) (local.get $value))))
