"""Run against the installed wheel, outside the Python source tree."""

import gc
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Barrier

import pytest
import wasmer_rl as rl

FIXTURE = Path(__file__).resolve().parents[2] / "world/tests/fixtures/counter.wat"
MODULE = FIXTURE.read_text()


@pytest.mark.parametrize("source", [MODULE, MODULE.encode()])
def test_borrow_pins_the_immutable_checkpoint(source):
    program = rl.Program(source)
    w = program.create()
    assert w.call("step", 9) == 10
    saved = w.snapshot()
    a, b = memoryview(saved), memoryview(saved)
    assert a.obj is saved and b.obj is saved
    assert a.readonly and a.nbytes == 65536 and a.format == "B"
    with pytest.raises(TypeError):
        a[0] = 1
    assert w.call("step", 7) == 18
    assert a[0] == 9 and memoryview(w.snapshot())[0] == 16
    del saved, w, program
    a.release()
    gc.collect()
    assert bytes(b[:4]) == (9).to_bytes(4, "little")
    b.release()
    with pytest.raises(ValueError):
        _ = b[0]


def test_fork_restore_reset_and_wrong_owner():
    program = rl.Program(MODULE)
    root = program.create()
    assert root.call("step", 2) == 3
    child = root.fork()
    old = root.snapshot()
    assert child.call("step", 7) == 11
    assert root.call("step", 4) == 8
    child.rewind(old)
    with pytest.raises(ValueError):
        child.rewind(rl.Program(MODULE).create().snapshot())
    assert child.call("step", 1) == 5
    child.reset()
    assert child.call("step", 1) == 2


def test_exact_numeric_conversions():
    w = rl.Program("""(module (memory (export "m") 1)
      (func (export "values") (param i64 f64 i32 f32) (result i64 f64 i32 f32)
        local.get 0 local.get 1 local.get 2 local.get 3))""").create()
    values = (2**63 - 1, -0.5, -(2**31), 2.75)
    assert w.call("values", *values) == values
    with pytest.raises(OverflowError):
        w.call("values", 2**63, 0, 0, 0)
    with pytest.raises(OverflowError):
        w.call("values", 1, 0, 2**31, 0)
    with pytest.raises(TypeError):
        w.call("values", 1.5, 0, 0, 0)
    with pytest.raises(TypeError):
        w.call("values", 1)
    with pytest.raises(KeyError):
        w.call("unknown")


def test_traps_and_budget_failures_leave_the_previous_state():
    w = rl.Program(MODULE, pages=1, fuel=1000).create()
    assert w.call("step", 1) == 2
    for _ in range(12):
        with pytest.raises(TimeoutError):
            w.call("spin")
        with pytest.raises(RuntimeError):
            w.call("trap")
        assert w.call("grow", 1) == -1
        assert w.pages == 1
    assert w.call("step", 1) == 4
    assert w.call("write", 0, 6) is None


def test_workers_share_code_and_keep_independent_state():
    root = rl.Program(MODULE).create()
    barrier = Barrier(4)

    def drive(index):
        w = root.fork()
        barrier.wait(timeout=10)
        for i in range(1, 65):
            assert w.call("step", index) == (index + 1) * i
        return w.snapshot()

    with ThreadPoolExecutor(max_workers=4) as pool:
        images = list(pool.map(drive, range(4)))
    assert [int.from_bytes(memoryview(s)[:4], "little") for s in images] == [0, 64, 128, 192]
    assert root.call("step", 0) == 1


@pytest.mark.parametrize("options", [{"pages": 0}, {"pages": 65537}, {"fuel": 0}])
def test_invalid_limits(options):
    with pytest.raises(ValueError):
        rl.Program(MODULE, **options)


def test_reject_invalid_input():
    with pytest.raises(TypeError):
        rl.Program(object())
    with pytest.raises(ValueError):
        rl.Program(b"malformed")
    with pytest.raises(ValueError):
        rl.Program('(module (import "host" "run" (func)) (memory (export "m") 1))')


def test_builder_limits_are_local_and_reusable():
    base = rl.World.builder(MODULE).pages(1)
    larger = base.pages(2).fuel(1000)
    assert isinstance(base, rl.WorldBuilder)
    assert base.create().call("grow", 1) == -1
    assert larger.create().call("grow", 1) == 1
    assert base.create().call("grow", 1) == -1
    with pytest.raises(TimeoutError):
        base.fuel(1).create().call("step", 1)
    with pytest.raises(ValueError):
        larger.fuel(0).compile()
    with pytest.raises(ValueError):
        base.pages(0).create()
    assert base.create().call("step", 1) == 2


def test_builder_binary_and_repeated_creation():
    # A minimal Wasm binary with a single private exported one-page memory.
    binary = bytes.fromhex("0061736d010000000503010001070a01066d656d6f72790200")
    assert rl.WorldBuilder(binary).create().pages == 1
    assert rl.World.create(binary).pages == 1
    program = rl.World.builder(MODULE).compile()
    assert program.create().call("step", 5) == 6
    assert program.create().call("step", 7) == 8
    assert rl.World.create(MODULE, pages=1).call("grow", 1) == -1
    assert rl.World.create(MODULE).call("grow", 1) == 1


def test_builder_validates_module_before_first_call():
    with pytest.raises(ValueError):
        rl.World.builder('(module (import "env" "a" (func)) (memory (export "m") 1))').create()
    with pytest.raises(ValueError):
        rl.World.builder("bad input").compile()


EPISODE = FIXTURE.with_name("episode.wat").read_text()


def test_episode_branching_and_stop_reasons():
    w = rl.World.create(EPISODE)
    assert w.reset(seed=42) == (42, {})
    assert w.step(1) == (43, 1.0, False, False, {"step": 1})
    active = w.snapshot()
    assert w.step(2) == (45, 2.0, True, False, {"step": 2})
    with pytest.raises(RuntimeError, match="episode finished"):
        w.step(1)
    w.rewind(active)
    assert w.step(3) == (46, 3.0, False, True, {"step": 2})
    with pytest.raises(RuntimeError, match="episode finished"):
        w.fork().step(1)
    assert w.reset() == (0, {})
    assert w.step(1) == (1, 1.0, False, False, {"step": 1})


def test_invalid_results_and_failed_resets_leave_the_branch_unchanged():
    w = rl.World.create(EPISODE)
    assert w.reset(seed=5) == (5, {})
    with pytest.raises(RuntimeError):
        w.reset(seed=99)
    for action in [-1, -2, -3]:
        with pytest.raises(RuntimeError):
            w.step(action)
    assert w.step(1) == (6, 1.0, False, False, {"step": 1})
    with pytest.raises(OverflowError):
        w.reset(seed=-1)
    assert w.step(1)[0] == 7
    assert w.reset(seed=2**64 - 1) == (-1, {})


def test_plain_world_reset_is_preserved():
    w = rl.World.create(MODULE)
    assert w.reset() is None
    with pytest.raises(KeyError):
        w.reset(seed=1)
    with pytest.raises(RuntimeError):
        w.step(7)
    assert w.call("step", 1) == 2
