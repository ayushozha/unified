"""Client-scoped compilation with per-checkout WASIX state."""

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Barrier
from weakref import ref

import pytest
from wasmer_rl import compiled, monty


def test_first_fallback_releases_the_package_bytes_while_the_session_is_open(monkeypatch):
    # bytes cannot be weakly referenced. Track a temporary owner around the real
    # loader and pass its bytes to the native host, which makes its own copy.
    owners = []
    verify = monty._verified_package
    native = monty._SessionHost

    class Package:
        def __init__(self, package):
            self.data = verify(package)
            owners.append(ref(self))

    monkeypatch.setattr(monty, "_verified_package", Package)
    monkeypatch.setattr(monty, "_SessionHost", lambda package, limit: native(package.data, limit))
    with compiled.Monty() as pool, pool.checkout() as session:
        assert session.feed_run("import sys\nsys.platform") == "wasix"
        assert len(owners) == 1 and owners[0]() is None


def test_only_fallback_loads_the_verified_package_once_per_pool(monkeypatch):
    reads = []
    read = Path.read_bytes

    def counted(path):
        if path.name == Path(monty.PACKAGE).name:
            reads.append(path)
        return read(path)

    monkeypatch.setattr(Path, "read_bytes", counted)
    pool = compiled.Monty()
    with pool:
        with pool.checkout() as session:
            assert session.feed_run("x=7\nx+1") == 8
        assert not reads
        for _ in range(2):
            with pool.checkout() as session:
                assert session.feed_run("import sys\nsys.platform") == "wasix"
                assert session.backend == "wasix"
        assert len(reads) == 1
    with pool, pool.checkout() as fresh:
        assert fresh.feed_run("import sys\nsys.platform") == "wasix"
        assert len(reads) == 2


@pytest.mark.parametrize("factory", [monty.Monty, compiled.Monty])
def test_overlapping_workspaces_and_globals_do_not_alias(factory):
    sync = Barrier(2, timeout=25)
    with factory() as pool:

        def write_and_read(value):
            with pool.checkout() as session:
                assert (
                    session.feed_run(
                        "saved=token\nwith open('/workspace/value','w') as f:\n    f.write(saved)\nsaved",
                        inputs={"token": value},
                    )
                    == value
                )
                sync.wait()
                return session.feed_run(
                    "with open('/workspace/value') as f:\n    found=f.read()\n[saved,found]"
                )

        with ThreadPoolExecutor(max_workers=2) as executor:
            assert list(executor.map(write_and_read, ["first", "second"])) == [
                ["first", "first"],
                ["second", "second"],
            ]
        with pool.checkout() as fresh:
            assert fresh.feed_run("import os\nos.path.exists('/workspace/value')") is False
            with pytest.raises(monty.MontyRuntimeError, match="NameError"):
                fresh.feed_run("saved")


def test_already_checked_out_guest_survives_pool_exit():
    pool = monty.Monty()
    pool.__enter__()
    with pool.checkout() as active:
        pool.__exit__(None, None, None)
        assert active.feed_run("2 + 2") == 4
        with pytest.raises(RuntimeError, match="closed"), pool.checkout():
            pass


def test_cancelled_checkout_does_not_poison_shared_client():
    cancel = compiled.RpcCancellation()
    with monty.Monty() as pool:
        with pool.checkout() as open_session:
            assert open_session.feed_run("x = 'first'\nx") == "first"
            cancel.cancel()
            with pytest.raises(RuntimeError, match="cancelled"), pool.checkout(cancel=cancel):
                pass
            assert open_session.feed_run("x") == "first"
        with pool.checkout() as fresh:
            assert fresh.feed_run("'x' in globals()") is False


def test_already_checked_out_compiled_session_can_fall_back_after_pool_exit():
    pool = compiled.Monty()
    pool.__enter__()
    with pool.checkout() as session:
        assert session.feed_run("total = 9\ntotal") == 9
        pool.__exit__(None, None, None)
        assert session.feed_run("import math\nmath.sqrt(total)") == 3


@pytest.mark.parametrize("reenter", [False, True])
def test_exit_during_checkout_keeps_the_original_session_owner(monkeypatch, reenter):
    # A caller's str subclass can let another task close the pool at the exact
    # point between checkout admission and creating a lazy Python session.
    pool = compiled.Monty()
    pool.__enter__()
    owner = pool._sessions
    opened = []
    checkout = monty._Sessions.checkout

    def remember(self, *args):
        opened.append(self)
        return checkout(self, *args)

    monkeypatch.setattr(monty._Sessions, "checkout", remember)

    class CloseDuringValidation(str):
        closed = False

        def __contains__(self, item):
            if not self.closed:
                self.closed = True
                pool.__exit__(None, None, None)
                if reenter:
                    pool.__enter__()
            return super().__contains__(item)

    try:
        with pool.checkout(script_name=CloseDuringValidation("script.py")) as active:
            assert active.feed_run("import sys\nsys.platform") == "wasix"
            assert opened == [owner]
        if reenter:
            assert pool._sessions is not owner
        else:
            with pytest.raises(RuntimeError, match="closed"), pool.checkout():
                pass
    finally:
        if reenter:
            pool.__exit__(None, None, None)
