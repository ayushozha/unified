"""Compare one-shot and reusable construction of a bounded Wasmer environment."""

from wasmer_rl import World

from python_trials import compare

SOURCE = """(module (memory (export "m") 1 2)
(func (export "step") (param i32) (result i32)
  (i32.add (local.get 0) (memory.grow (i32.const 1)))))"""
COUNT = 129


def setup(reuse):
    program = World.builder(SOURCE).pages(1).fuel(1000).compile() if reuse else None

    def step(i):
        w = program.create() if program else World.create(SOURCE, pages=1, fuel=1000)
        value = w.call("step", i)
        if value != i - 1 or w.pages != 1:
            raise ValueError("growth limit escaped")
        return value.to_bytes(4, "little", signed=True)

    return step


if __name__ == "__main__":
    compare("SDK-04", __file__, setup, COUNT,
            b"".join((i - 1).to_bytes(4, "little", signed=True) for i in range(COUNT)),
            "Compare World.create on every iteration to a configured builder compiled once. "
            "Each new guest attempts to grow beyond one page and must remain at its original size.")
