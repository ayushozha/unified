"""A checkout keeps its globals across changes to the current feed's grants."""

import pytest
from wasmer_rl import RpcCancellation
from wasmer_rl.monty import Monty, MontyRuntimeError, MontySyntaxError


def test_same_scope_closures_shadowing_and_late_grants():
    code = """
scope = globals()
original_class = type(scope)
def make(offset):
    def read(items):
        return offset + bias + len(items)
    return read
read = make(3)
read([1, 2])
"""
    calls = []

    def measure(items):
        calls.append(items)
        return 20

    with Monty() as pool, pool.checkout() as s:
        assert s.feed_run(code, inputs={"bias": 2}) == 7
        assert s.feed_run("read([4])", external_lookup={"len": measure}) == 25
        assert s.feed_run("read([4])", inputs={"bias": 8}) == 12
        assert s.feed_run("len = lambda items: 30\nread([])", external_lookup={"len": measure}) == 41
        assert s.feed_run("del len\nread([])") == 11
        assert s.feed_run("scope is globals() is read.__globals__ and type(scope) is original_class")
        observations = "['len' in scope, scope.get('len'), sum(range(5)), ord('A')]"
        assert s.feed_run(observations) == [False, None, 10, 65]
        with pytest.raises(MontyRuntimeError, match="KeyError"):
            s.feed_run("scope['len']")
    assert calls == [[4]]


def test_each_function_keeps_its_own_builtins():
    with Monty() as pool, pool.checkout() as s:
        s.feed_run("def old():\n    return len([1])")
        s.feed_run("__builtins__ = dict(__builtins__, len=lambda items: 77)")
        s.feed_run("def new():\n    return len([1])")
        assert s.feed_run("[old(), new(), len([1])]") == [1, 77, 77]
        assert s.feed_run("[old(), new()]", external_lookup={"len": lambda items: 19}) == [19, 19]
        assert s.feed_run("[old(), new()]") == [1, 77]


def test_lazy_values_saved_aliases_and_recovery_after_errors():
    seen = []
    with Monty() as pool, pool.checkout() as s:
        with pytest.raises(MontyRuntimeError, match="NameError"):
            s.feed_run("quota")
        grants = {"record": seen.append, "quota": 8}
        assert s.feed_run("saved = record\nquota", external_lookup=grants) == 8
        assert s.feed_run("quota") == 8
        with pytest.raises(MontyRuntimeError, match="external call failed"):
            s.feed_run("saved(1)")
        with pytest.raises(MontySyntaxError):
            s.feed_run("?", external_lookup={"record": seen.append})
        with pytest.raises(MontyRuntimeError, match="NameError"):
            s.feed_run("record(2)")
        s.feed_run("saved(3)", external_lookup={"record": seen.append})
        assert s.feed_run("quota + 2") == 10
    assert seen == [3]


def test_guest_descriptor_is_never_invoked_by_grant_management():
    source = """
events = []
class Override:
    def __get__(self, obj, owner):
        events.append('lookup')
        return lambda key: 44
type(globals()).__missing__ = Override()
"""
    with Monty() as pool, pool.checkout() as s:
        s.feed_run(source)
        assert s.feed_run("events", external_lookup={"number": 11}) == []
        assert s.feed_run("number", external_lookup={"number": 11}) == 44
        assert s.feed_run("events") == ["lookup"]
        assert s.feed_run("number") == 44


def test_guest_removal_or_edit_of_active_hook_survives_transitions():
    grant = {"number": 11}
    with Monty() as pool:
        with pool.checkout() as s:
            s.feed_run("del type(globals()).__missing__", external_lookup=grant)
            assert s.feed_run("len([5])") == 1
            with pytest.raises(MontyRuntimeError, match="NameError"):
                s.feed_run("number", external_lookup=grant)
        with pool.checkout() as s:
            edit = "def custom(self, name):\n    return 42\n"
            s.feed_run(edit + "type(globals()).__missing__.__code__ = custom.__code__", external_lookup=grant)
            assert s.feed_run("number") == 42
            assert s.feed_run("number", external_lookup=grant) == 42
        with pool.checkout() as fresh:
            assert fresh.feed_run("number", external_lookup=grant) == 11


def test_cancel_after_switching_to_a_bound_feed():
    stop = RpcCancellation()
    with Monty() as pool, pool.checkout(cancel=stop) as s:
        assert s.feed_run("sum(range(9))") == 36
        with pytest.raises(MontyRuntimeError, match="cancelled"):
            s.feed_run("stop()\n42", external_lookup={"stop": stop.cancel})


def test_refused_code_inspection_does_not_break_the_next_feed():
    code = """
import sys
def deny_code(event, args):
    if event == 'object.__getattr__' and args[1] == '__code__':
        raise PermissionError('inspection blocked')
sys.addaudithook(deny_code)
"""
    with Monty() as pool, pool.checkout() as s:
        s.feed_run(code, external_lookup={"unused": 9})
        assert s.feed_run("sum(range(5))") == 10
        assert s.feed_run("answer", external_lookup={"answer": 42}) == 42
        with pytest.raises(MontyRuntimeError, match="PermissionError: inspection blocked"):
            s.feed_run("deny_code.__code__")


def test_change_during_code_inspection_is_preserved():
    code = """
import sys
cls = type(globals())
edits = []
def changed(self, key):
    return 37
def change(event, args):
    if event == 'object.__getattr__' and args[1] == '__code__' and not edits:
        edits.append(1)
        cls.__missing__ = changed
sys.addaudithook(change)
"""
    with Monty() as pool, pool.checkout() as s:
        s.feed_run(code, external_lookup={"unused": 9})
        assert s.feed_run("changed.__code__\nmissing") == 37
        assert s.feed_run("missing", external_lookup={"missing": 29}) == 37


def test_grant_transitions_do_not_inspect_hook_code():
    source = """
import sys
inspected = []
def observe(event, args):
    if event == 'object.__getattr__' and args[1] == '__code__':
        if getattr(args[0], '__name__', None) == '__missing__':
            inspected.append(event)
sys.addaudithook(observe)
def size(items):
    return len(items)
"""
    with Monty() as pool, pool.checkout() as s:
        s.feed_run(source)
        for value in (17, 23):
            assert s.feed_run("size([0])", external_lookup={"len": lambda items, v=value: v}) == value
            assert s.feed_run("size([0])") == 1
        assert s.feed_run("inspected") == []


def test_removal_of_guest_override_before_a_first_grant_is_respected():
    with Monty() as pool, pool.checkout() as s:
        s.feed_run("cls = type(globals())\ncls.__missing__ = lambda self, name: 31")
        assert s.feed_run("absent") == 31
        s.feed_run("del cls.__missing__")
        with pytest.raises(MontyRuntimeError, match="NameError"):
            s.feed_run("absent", external_lookup={"absent": 11})
        assert s.feed_run("len([1])") == 1
