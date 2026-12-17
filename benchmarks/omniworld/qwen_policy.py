"""Constrained autoregressive tool generation with the real local CPU policy."""

import math
import sys
from dataclasses import dataclass
from functools import lru_cache
from pathlib import Path

import torch
from peft import get_peft_model

from chronolab_contract import SERVICE_PATHS
from chronolab_ledger import ORDER_LAYOUTS

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/rl-python/examples"))
from qwen_model import load_model, lora_config

MAX_NEW_TOKENS = 96
MAX_CONTEXT = 256


def queries(layout):
    units, price, total = ORDER_LAYOUTS[layout]
    return tuple(
        f"<sql>SELECT {query}</sql>"
        for query in (
            f"sum(abs({total}-{units}*{price})) FROM orders",
            "count(*) FROM orders WHERE settled IS NULL",
            "min(due) FROM incidents",
            "sum(fitted) FROM model_registry",
        )
    )


def calls(*names):
    return tuple(f"<python>{name}()</python>" for name in names)


def patches():
    commands = []
    for path, signature in SERVICE_PATHS.items():
        name, params = signature[:-1].split("(")
        left, right = params.split(", ")
        # Select only expressions that stay in bounds for every public input.
        for op in {"allow": ("<", ">", "<=", ">="), "invoice": ("*", "+"), "quote": ("+", "-")}[name]:
            body = f"def {signature}: return {left} {op} {right}"
            commands.append(f'<patch file="{path}">{body}</patch>')
    return tuple(commands)


@dataclass(frozen=True, slots=True)
class Node:
    context: tuple[int, ...]
    legal: tuple[int, ...]


@dataclass(frozen=True, slots=True)
class Choice:
    node: Node
    index: int
    logp: float


@dataclass(frozen=True, slots=True)
class Command:
    text: str
    tokens: tuple[int, ...]
    choices: tuple[Choice, ...]


def trie(entries):
    """A prefix-free language. Every leaf is an exact command."""
    tree = {}
    for text, tokens in entries:
        if not 0 < len(tokens) <= MAX_NEW_TOKENS:
            raise ValueError("invalid tool length")
        branch = tree
        for token in tokens:
            if None in branch:
                raise ValueError("ambiguous prefix")
            branch = branch.setdefault(token, {})
        if branch:
            raise ValueError("ambiguous command")
        branch[None] = text
    if not tree:
        raise ValueError("empty grammar")
    return tree


class Policy:
    def __init__(self, seed, temperature=1.0):
        if not math.isfinite(temperature) or temperature <= 0:
            raise ValueError("expected a positive finite temperature")
        self.temperature = temperature
        self.tokenizer, model = load_model(seed)
        self.net = get_peft_model(model, lora_config()).eval()
        if self.net.device.type != "cpu":
            raise RuntimeError("expected CPU weights")
        # Keep tokenization caches local to the model instance.
        self.grammar = lru_cache(maxsize=32)(self._grammar)
        self.prompt = lru_cache(maxsize=64)(self._prompt)

    def _grammar(self, texts):
        def encode(text):
            tokens = self.tokenizer.encode(text, add_special_tokens=False)
            if self.tokenizer.decode(tokens) != text:
                raise ValueError("tool did not round trip")
            return tokens

        return trie((text, encode(text)) for text in texts)

    def _prompt(self, text):
        prompt = self.tokenizer.apply_chat_template(
            [
                {"role": "system", "content": "Repair the store. Emit one tool call."},
                {"role": "user", "content": text},
            ],
            tokenize=False,
            add_generation_prompt=True,
        )
        tokens = self.tokenizer.encode(prompt, add_special_tokens=False)
        if len(tokens) > MAX_CONTEXT:
            raise ValueError("prompt over budget")
        return tuple(tokens)

    def scores(self, nodes):
        """Log probabilities over each legal set. Keep the PEFT gradient path."""
        unique = list(dict.fromkeys(n.context for n in nodes))
        positions = {context: i for i, context in enumerate(unique)}
        lengths = torch.tensor([len(context) for context in unique])
        width = int(lengths.max())
        ids = torch.tensor(
            [context + (self.tokenizer.pad_token_id,) * (width - len(context)) for context in unique]
        )
        mask = torch.arange(width)[None, :] < lengths[:, None]
        base = self.net.get_base_model()
        hidden = base.model(input_ids=ids, attention_mask=mask.long(), use_cache=False).last_hidden_state
        states = hidden[torch.arange(len(unique)), lengths - 1]
        rows = states[[positions[n.context] for n in nodes]]
        size = max(len(n.legal) for n in nodes)
        legal = torch.tensor([n.legal + (-1,) * (size - len(n.legal)) for n in nodes])
        weights = base.lm_head.weight[legal.clamp(min=0)]
        logits = torch.einsum("bh,bkh->bk", rows, weights).float() / self.temperature
        if not torch.isfinite(logits).all():
            raise ArithmeticError("non-finite model scores")
        return logits.masked_fill(legal < 0, -torch.inf).log_softmax(-1)

    @torch.no_grad()
    def sample(self, requests, generators=None):
        """Sample one tool per public prompt. Omit generators for greedy decoding."""
        if generators is not None and len(generators) != len(requests):
            raise ValueError("one random stream per request")
        prompts = [self.prompt(prompt) for prompt, _ in requests]
        branches = [self.grammar(tuple(options)) for _, options in requests]
        sequences = [[] for _ in prompts]
        history = [[] for _ in prompts]
        while True:
            indices, nodes = [], []
            for i, branch in enumerate(branches):
                while None not in branch and len(branch) == 1:
                    token = next(iter(branch))
                    sequences[i].append(token)
                    branch = branches[i] = branch[token]
                if None not in branch:
                    indices.append(i)
                    nodes.append(Node(prompts[i] + tuple(sequences[i]), tuple(branch)))
            if not nodes:
                break
            scores = self.scores(nodes)
            for i, node, row in zip(indices, nodes, scores, strict=True):
                if generators is None:
                    index = int(row.argmax())
                else:
                    index = int(torch.multinomial(row[: len(node.legal)].exp(), 1, generator=generators[i]))
                history[i].append(Choice(node, index, float(row[index])))
                token = node.legal[index]
                sequences[i].append(token)
                branches[i] = branches[i][token]
        return [
            Command(branch[None], tuple(tokens), tuple(choices))
            for branch, tokens, choices in zip(branches, sequences, history, strict=True)
        ]
