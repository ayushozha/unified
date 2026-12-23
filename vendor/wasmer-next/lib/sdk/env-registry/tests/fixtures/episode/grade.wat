;; Score a final observation from 0 to 1 by its distance from a private target.
(module
  (memory (export "memory") 1 1)
  (data (i32.const 0) "\2a\00\00\00")
  (func (export "grade") (param $observation i32) (result f64)
    (f64.div (f64.const 1)
      (f64.add (f64.const 1)
        (f64.abs (f64.sub
          (f64.convert_i32_s (local.get $observation))
          (f64.convert_i32_s (i32.load (i32.const 0)))))))))
