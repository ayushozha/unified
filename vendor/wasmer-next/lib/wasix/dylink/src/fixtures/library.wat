;; A shared library as wasm-ld links one with `-shared --shared-memory`: passive data
;; segments, the start function `__wasm_init_memory` from lld/wasm/Writer.cpp (its once flag
;; is at offset 12 of the library's data), and the exported relocation and TLS helpers.
;; Data layout from `__memory_base`: 0 `.tdata`, 4 `.data`, 8 a pointer to `ext`, 12 the flag.
(module
  (import "env" "memory" (memory 1 4 shared))
  (import "env" "__indirect_function_table" (table 3 funcref))
  (import "env" "__memory_base" (global $base i32))
  (import "env" "__table_base" (global $table i32))
  (import "GOT.mem" "ext" (global $ext (mut i32)))
  (global $tls (export "__tls_base") (mut i32) (i32.const 0))
  (global (export "__tls_size") i32 (i32.const 4))
  (global (export "__tls_align") i32 (i32.const 4))
  (global (export "counter") i32 (i32.const 0))
  (func $f (export "f") (result i32) i32.const 42)
  (func (export "tls_value") (result i32) global.get $tls i32.load)
  (func $__wasm_init_memory (local i32)
    global.get $base i32.const 12 i32.add local.set 0
    block block block
      local.get 0 i32.const 0 i32.const 1 i32.atomic.rmw.cmpxchg
      br_table 0 1 2
    end
      global.get $base global.set $tls
      global.get $base i32.const 0 i32.const 4 memory.init $tdata
      global.get $base i32.const 4 i32.add i32.const 0 i32.const 3 memory.init $data
      local.get 0 i32.const 2 i32.atomic.store
      local.get 0 i32.const -1 memory.atomic.notify drop
      br 1
    end
      local.get 0 i32.const 1 i64.const -1 memory.atomic.wait32 drop
    end
    data.drop $data)
  (func (export "__wasm_apply_data_relocs")
    global.get $base i32.const 8 i32.add global.get $ext i32.store)
  (func (export "__wasm_init_tls") (param i32)
    local.get 0 global.set $tls
    local.get 0 i32.const 0 i32.const 4 memory.init $tdata)
  (elem (global.get $table) func $f)
  (data $tdata "\0b\00\00\00")
  (data $data "new")
  (start $__wasm_init_memory))
