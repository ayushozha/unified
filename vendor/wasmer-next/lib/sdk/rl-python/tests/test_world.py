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


def test_batch_order_selective_reset_and_template_independence():
    template = rl.World.create(EPISODE)
    template.reset(seed=10)
    template.step(1)
    pool = rl.Pool(template, 3)
    assert len(pool) == 3 and 1 <= pool.workers <= 3
    result = pool.step_batch([1, 2, 3])
    assert [s[0] for s in result] == [12, 13, 14]
    assert result[1][2:4] == (True, False)
    assert result[2][2:4] == (False, True)
    with pytest.raises(RuntimeError, match="environment 1"):
        pool.step_batch([1, 1, 1])
    assert pool.reset_batch([None, 40, 50]) == [None, (40, {}), (50, {})]
    result = pool.step_batch([1, 1, 1])
    assert [s[0] for s in result] == [13, 41, 51]
    assert [s[4]["step"] for s in result] == [3, 1, 1]
    assert template.step(1)[0] == 12


def test_failed_batch_preserves_every_lane():
    template = rl.World.create(EPISODE)
    for size, workers in [(0, 1), (1, 0), (2, 3), (2**50, 1)]:
        with pytest.raises(ValueError):
            rl.Pool(template, size, workers=workers)
    pool = rl.Pool(template, 3, workers=1)
    assert pool.workers == 1
    for actions in ([], [1], [1] * 4):
        with pytest.raises(ValueError):
            pool.step_batch(actions)
    with pytest.raises(OverflowError):
        pool.step_batch([1, 1, 2**40])
    for bad in [-1, -2, -3]:
        with pytest.raises(RuntimeError, match="environment 1"):
            pool.step_batch([1, bad, -1])
    with pytest.raises(RuntimeError, match="environment 2"):
        pool.reset_batch([12, 13, 99])
    assert pool.step_batch([1] * 3) == [(1, 1.0, False, False, {"step": 1})] * 3


def test_parallel_step_releases_interpreter_and_excludes_reentrant_calls():
    spin = """(module (memory (export "m") 1 1)
        (func (export "step") (param i32) (result i32 f64 i32 i32)
            (loop br 0) unreachable))"""
    pool = rl.Pool(rl.World.create(spin, fuel=30_000_000), 2)
    # A Python thread can observe the exclusive Rust borrow only during the native call.
    with ThreadPoolExecutor(max_workers=1) as executor:
        future = executor.submit(pool.step_batch, [0, 0])
        observed_borrow = False
        while not future.done():
            try:
                len(pool)
            except RuntimeError as error:
                assert "borrow" in str(error).lower()
                observed_borrow = True
                break
        with pytest.raises(TimeoutError, match="environment 0"):
            future.result(timeout=10)
    assert observed_borrow


def test_checkpoint_restarts_in_an_independent_interpreter(tmp_path):
    import subprocess
    import sys

    world = rl.World.create(EPISODE)
    world.reset(seed=36)
    world.step(4)
    path = tmp_path / "running.wchk"
    world.save(path)
    assert path.read_bytes().startswith(b"WCHKIMG")
    script = """
from pathlib import Path
import sys
import wasmer_rl as rl
world = rl.World.create(Path(sys.argv[1]).read_bytes())
world.restore(sys.argv[2])
assert world.step(1) == (41, 1.0, False, False, {"step": 2})
world.step(3)
world.save(sys.argv[2])
"""
    subprocess.run([sys.executable, "-I", "-c", script, FIXTURE.with_name("episode.wat"), path],
                   check=True, timeout=30)
    assert world.step(1)[0] == 41
    world.restore(path)
    with pytest.raises(RuntimeError, match="episode finished"):
        world.step(1)


def test_corrupted_or_incompatible_checkpoints_leave_live_guest_unchanged(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    path = Path("test.wchk")
    world = rl.World.create(MODULE)
    assert world.call("step", 1) == 2
    world.save(path)
    saved = path.read_bytes()
    with pytest.raises(ValueError):
        rl.World.create(MODULE + " ").restore(path)
    with pytest.raises(ValueError):
        rl.World.create(MODULE, pages=128).restore(path)
    for blob in (saved[:-1], b"", saved[:50], saved[:-1] + bytes([saved[-1] ^ 1])):
        path.write_bytes(blob)
        with pytest.raises(ValueError):
            world.restore(path)
    with path.open("wb") as f:
        f.truncate(1 << 30)
    with pytest.raises(ValueError, match="limit"):
        world.restore(path)
    with pytest.raises(FileNotFoundError):
        world.restore("absent.wchk")
    with pytest.raises(OSError):
        world.save(tmp_path)
    assert world.call("step", 1) == 4
    assert list(tmp_path.iterdir()) == [tmp_path / path]


def test_diff_includes_memory_globals_and_episode_state():
    world = rl.World.create(EPISODE)
    before = world.snapshot()
    world.step(5)
    changes = world.diff(before)
    assert changes["changed_globals"] and not changes["identical"]
    assert changes["memory"]["sample_changed_chunk_indices"] == [0]
    assert changes["episode_before"] == (0, False)
    assert changes["episode_after"] == (1, False)
    world.rewind(before)
    assert world.diff(before)["identical"]
    with pytest.raises(ValueError):
        rl.World.create(EPISODE).diff(before)


@pytest.mark.parametrize("stop", [2, 3, -1, -2, -3])
def test_lazy_trace_reports_failures_and_never_advances_live_world(stop):
    live = rl.World.create(EPISODE)
    live.reset(seed=5)
    consumed = []

    def actions():
        consumed.append(1)
        yield 1
        consumed.append(stop)
        yield stop
        pytest.fail("advanced after a stop")

    trace = rl.trace(live, actions())
    live.reset(seed=10)
    before = live.snapshot()
    assert not consumed
    first = next(trace)
    assert first["result"][0] == 6 and consumed == [1]
    last = next(trace)
    if stop < 0:
        assert last["result"] is None and last["error"]["type"] == "RuntimeError"
        assert last["diff"]["identical"]
    else:
        assert last["error"] is None and last["result"][2:4] == (stop == 2, stop == 3)
        assert last["diff"]["episode_after"] == (2, True)
    assert list(trace) == []
    assert live.diff(before)["identical"]


def test_agent_budget_is_shared_and_survives_checkpoint_restore(tmp_path):
    budget = rl.AgentBudget(fuel=10000, calls=4)
    w = rl.World.create(EPISODE)
    saved = tmp_path / "before.wchk"
    w.save(saved)
    w.attach_budget(budget)
    with pytest.raises(ValueError):
        w.attach_budget(rl.AgentBudget(fuel=100, calls=5))
    w.reset(seed=5)
    fork = w.fork()
    before = w.snapshot()
    fork.step(1)
    w.step(2)
    w.restore(saved)
    w.rewind(before)
    fuel, calls = budget.remaining
    assert 0 < fuel < 10000 and calls == 1
    assert w.step(1)[0] == 6
    with pytest.raises(RuntimeError, match="call limit"):
        fork.reset(seed=4)
    assert budget.remaining[1] == 0


def test_shared_batch_uses_deterministic_budget_order():
    budget = rl.AgentBudget(fuel=10000, calls=2)
    w = rl.World.create(EPISODE)
    w.attach_budget(budget)
    assert rl.Pool(w, 3).workers == 1
    with pytest.raises(ValueError):
        rl.Pool(w, 3, workers=2)
    pool = rl.Pool(w, 3)
    with pytest.raises(RuntimeError, match="environment 2: agent budget"):
        pool.step_batch([1] * 3)
    assert budget.remaining[1] == 0
    with pytest.raises(RuntimeError, match="environment 0: agent budget"):
        pool.step_batch([1] * 3)


def test_trace_and_failed_resets_do_not_refund_spent_fuel():
    budget = rl.AgentBudget(fuel=5000, calls=5)
    w = rl.World.create(EPISODE, fuel=1000)
    w.attach_budget(budget)
    frame = next(rl.trace(w, [-1]))
    assert frame["diff"]["identical"] and budget.remaining == (4000, 4)
    with pytest.raises(RuntimeError):
        w.reset(seed=99)
    assert budget.remaining == (3000, 3)
    w.step(1)
    assert 2000 < budget.remaining[0] < 3000


def test_world_config_caps_and_timeout_rollback():
    cfg = rl.WorldConfig(pages=1, fuel=50_000_000_000, timeout_ms=30)
    with pytest.raises(AttributeError):
        cfg.pages = 2
    world = cfg.create(MODULE)
    assert world.call("grow", 1) == -1
    before = world.snapshot()
    with pytest.raises(TimeoutError, match="deadline"):
        world.call("spin")
    assert world.diff(before)["identical"]
    assert world.call("step", 4) == 5
    assert cfg.compile(MODULE.encode()).create().call("read", 0) == 0
    with pytest.raises(TimeoutError, match="instruction"):
        rl.WorldConfig(fuel=1).create(MODULE).call("step", 1)


def test_world_config_rejects_limits_it_cannot_enforce():
    for options in ({"timeout_ms": 0}, {"pages": True}, {"output_bytes": -1}, {"fuel": 1.5}):
        with pytest.raises(ValueError):
            rl.WorldConfig(**options)
    with pytest.raises(ValueError):
        rl.WorldConfig(fuel=2**63).create(MODULE)
    for options in ({"manifest": "{}"}, {"output_bytes": 0}):
        with pytest.raises(ValueError, match="command sandbox"):
            rl.WorldConfig(**options).create(MODULE)
    for options in ({"fuel": 1000}, {"pages": 1}):
        with pytest.raises(ValueError, match="numeric world"):
            rl.WorldConfig(**options).sandbox([b"invalid"])


def test_branch_timeout_and_recovery_on_separate_workers():
    cfg = rl.WorldConfig(timeout_ms=40, fuel=50_000_000_000)
    parent = cfg.create(MODULE)
    barrier = Barrier(4)

    def run(i):
        world = parent.fork()
        barrier.wait(timeout=10)
        with pytest.raises(TimeoutError, match="deadline"):
            world.call("spin")
        return world.call("step", i)

    with ThreadPoolExecutor(max_workers=4) as workers:
        assert list(workers.map(run, range(4))) == [1, 2, 3, 4]
    assert parent.call("read", 0) == 0
