"""Real-model checks use only a pinned local model and the incident worker."""

import math
import os

import pytest

torch = pytest.importorskip("torch")
pytest.importorskip("peft")

from qwen_policy import MAX_NEW_TOKENS, Policy, calls, load_model, patches, queries, trie


@pytest.mark.parametrize(
    "grammar",
    [
        [],
        [("empty", [])],
        [("large", [1] * (MAX_NEW_TOKENS + 1))],
        [("one", [1]), ("another", [1])],
        [("first", [1]), ("second", [1, 2])],
        [("second", [1, 2]), ("first", [1])],
    ],
)
def test_invalid_grammar(grammar):
    with pytest.raises(ValueError):
        trie(grammar)


@pytest.mark.parametrize("temperature", [0, -1, float("nan"), float("inf")])
def test_invalid_temperature(temperature):
    with pytest.raises(ValueError):
        Policy(17, temperature)


def test_refuse_wrong_weights(monkeypatch, tmp_path):
    (tmp_path / "model.safetensors").write_bytes(b"wrong file")
    monkeypatch.setenv("QWEN_ROOT", str(tmp_path))
    with pytest.raises(ValueError, match="unexpected Qwen"):
        load_model(17)


@pytest.fixture(scope="module")
def policy():
    if "QWEN_ROOT" not in os.environ:
        pytest.skip("set QWEN_ROOT to the verified local model")
    return Policy(17, 1.6)


def test_batch_against_causal_lm(policy):
    requests = [
        ("Check sales.", queries("store")),
        ("Fix the checkout and risk services.", patches()),
        ("Settle invoices.", calls("reconcile", "settle", "observe")),
        ("Check sales.", queries("store")),
    ]
    batch = policy.sample(requests)
    assert batch[0] == batch[-1]
    choices = [c for result in batch for c in result.choices]
    assert len(batch[1].choices) == 2
    scores = policy.scores([c.node for c in choices])
    chosen = scores[torch.arange(len(choices)), [c.index for c in choices]]
    with torch.no_grad():
        for row, c in zip(scores, choices, strict=True):
            raw = policy.net(
                input_ids=torch.tensor([c.node.context]), logits_to_keep=1, use_cache=False
            ).logits
            expected = (raw[0, -1, list(c.node.legal)].float() / policy.temperature).log_softmax(-1)
            torch.testing.assert_close(row[: len(expected)], expected, atol=2e-4, rtol=1e-5)
            assert row[len(expected) :].isneginf().all()
            assert math.isclose(c.logp, float(expected[c.index]), abs_tol=2e-4)
    chosen.mean().backward()
    gradients = [p.grad for p in policy.net.parameters() if p.requires_grad]
    assert all(g is not None and torch.isfinite(g).all() for g in gradients)
    assert any(g.abs().max() > 0 for g in gradients)
    assert all(p.grad is None for p in policy.net.parameters() if not p.requires_grad)
    policy.net.zero_grad(set_to_none=True)


def test_streams_and_forced_tokens(policy):
    requests = [("Repair.", patches())] * 8

    def sample():
        return policy.sample(requests, [torch.Generator().manual_seed(i) for i in range(len(requests))])

    batch = sample()
    assert batch == sample()
    for result in batch:
        assert policy.tokenizer.decode(result.tokens) == result.text
        assert result.text in patches()
        for choice in result.choices:
            offset = len(choice.node.context) - len(policy.prompt("Repair."))
            assert choice.node.context == policy.prompt("Repair.") + result.tokens[:offset]
            assert result.tokens[offset] == choice.node.legal[choice.index]
    only = policy.sample([("Stop.", ("<submit/>",))])[0]
    assert only.choices == ()
    assert policy.sample([]) == []
    with pytest.raises(ValueError, match="one random"):
        policy.sample(requests, [])
    with pytest.raises(ValueError, match="budget"):
        policy.prompt("long " * 300)


@pytest.mark.skipif("UNIFIED_INCIDENT_WORKER" not in os.environ, reason="needs guest worker")
def test_grammar_in_live_guest(policy):
    from chronolab_scenarios import scenario
    from chronolab_worker import IncidentWorker

    with IncidentWorker() as worker:
        for split, index in [("train", 3), ("evaluation", 3), ("evaluation", 7)]:
            case = scenario(split, index)
            worker.open(case)
            worker.save(0)
            for command in queries(case.layout) + patches():
                worker.restore(0)
                tool = policy.sample([("Check.", (command,))])[0]
                assert worker.turn(tool.text)["ok"], tool
        worker.restore(0)
        prompt = "Check orders."
        for choices in (
            queries(case.layout),
            calls("reconcile", "settle", "filter"),
            patches(),
            ("<pytest/>", "<submit/>"),
        ):
            command = policy.sample([(prompt, choices)])[0]
            reply = worker.turn(command.text)
            prompt = f"After {command.text}, result {reply['result']}, error {reply['error']}. Repair."
        if not reply["done"]:
            worker.turn("<submit/>")
        assert 0 <= worker.grade()["reward"] <= 2
