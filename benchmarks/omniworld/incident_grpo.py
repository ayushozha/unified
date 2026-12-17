"""Group-relative policy gradients for verified, constrained commands on CPU."""

import math
from collections import defaultdict
from itertools import batched
from statistics import fmean

import torch
from incident_rollout import GROUP

MICRO_BATCH = 4
LEARNING_RATE = 5e-5
CLIP = 0.2
BETA = 0.04
TEMPERATURE = 1.6
SEED = 17


def advantages(rewards):
    values = torch.as_tensor(rewards, dtype=torch.float32)
    if (
        values.shape != (GROUP,)
        or not torch.isfinite(values).all()
        or not ((0 <= values) & (values <= 2)).all()
    ):
        raise ValueError("expected one finite private reward per trajectory")
    if values.max() == values.min():
        return torch.zeros_like(values)
    return (values - values.mean()) / (values.std() + 1e-4)


def objective(logps, reference, actions, behavior, credit):
    """Clipped surrogate and exact KL over just the allowed next tokens."""
    mask = torch.isfinite(reference)
    if not torch.equal(mask, torch.isfinite(logps)) or not mask.gather(1, actions[:, None]).all():
        raise ValueError("mismatched legal tokens")
    chosen = logps.gather(1, actions[:, None]).squeeze(-1)
    log_ratio = chosen - behavior
    ratio = log_ratio.exp()
    direct = ratio * credit
    clipped = ratio.clamp(1 - CLIP, 1 + CLIP) * credit
    # A padded alternative has zero probability. Never subtract two infinities.
    difference = logps.masked_fill(~mask, 0) - reference.masked_fill(~mask, 0)
    kl = (logps.exp() * difference).sum(-1)
    loss = -torch.minimum(direct, clipped) + BETA * kl
    if not torch.isfinite(loss).all():
        raise ArithmeticError("invalid GRPO loss")
    return loss, kl, log_ratio, direct > clipped


def trajectory_choices(lanes):
    return [
        [choice for step in lane.steps[lane.prefix :] for choice in step.command.choices] for lane in lanes
    ]


def turn_credit(lanes):
    """Use only the command at the fork. Later decisions estimate its return."""
    if len(lanes) != GROUP:
        raise ValueError("expected a complete branch group")
    fork = lanes[0].prefix
    if type(fork) is not int or fork < 1:
        raise ValueError("expected a shared prefix")
    commands = []
    by_command = defaultdict(list)
    for lane in lanes:
        if (
            lane.prefix != fork
            or len(lane.steps) <= fork
            or any(lane.steps[i] is not lanes[0].steps[i] for i in range(fork))
        ):
            raise ValueError("unrelated branch states")
        if not lane.steps[-1].reply["done"] or lane.grade is None:
            raise ValueError("missing terminal grade")
        reward = lane.grade["reward"]
        if not 0 <= reward <= 2:
            raise ValueError("out-of-range grade")
        command = lane.steps[fork].command
        if not command.choices or (commands and command.choices[0].node != commands[0].choices[0].node):
            raise ValueError("mismatched decision context")
        commands.append(command)
        by_command[command.tokens].append(reward)
    returns = {tokens: fmean(grades) for tokens, grades in by_command.items()}
    return [c.choices for c in commands], [returns[c.tokens] for c in commands]


class Learner:
    def __init__(self, policy, updates):
        if type(updates) is not int or updates < 1:
            raise ValueError("positive update count required")
        self.policy = policy
        self.updates = updates
        self.parameters = [p for p in policy.net.parameters() if p.requires_grad]
        self.optimizer = torch.optim.AdamW(self.parameters, lr=LEARNING_RATE, weight_decay=0)
        self.schedule = torch.optim.lr_scheduler.CosineAnnealingLR(self.optimizer, T_max=updates)

    def train(self, lanes):
        return self.update(trajectory_choices(lanes), [lane.grade["reward"] for lane in lanes])

    def train_turn(self, lanes):
        return self.update(*turn_credit(lanes))

    def update(self, trajectories, rewards):
        """One optimizer step. Normalize inside each trajectory, then across the group."""
        if self.schedule.last_epoch >= self.updates:
            raise ValueError("training budget exhausted")
        credit = advantages(rewards)
        if len(trajectories) != GROUP or not all(trajectories):
            raise ValueError("one nonempty decision sequence per trajectory required")
        records = [
            (choice, float(value), 1 / (GROUP * len(sequence)))
            for sequence, value in zip(trajectories, credit, strict=True)
            for choice in sequence
        ]
        # Exact repeated contexts need only one autograd trace.
        contexts = {}
        for choice, value, weight in records:
            contexts.setdefault(choice.node.context, []).append((choice, value, weight))
        self.optimizer.zero_grad(set_to_none=True)
        loss_sum = divergence = max_delta = 0.0
        clips = 0
        for batch in batched(contexts.values(), MICRO_BATCH):
            items = [item for group in batch for item in group]
            nodes = [c.node for c, _, _ in items]
            with torch.no_grad(), self.policy.net.disable_adapter():
                reference = self.policy.scores(nodes)
            logps = self.policy.scores(nodes)
            loss, kl, delta, clipped = objective(
                logps,
                reference,
                torch.tensor([c.index for c, _, _ in items]),
                torch.tensor([c.logp for c, _, _ in items]),
                torch.tensor([v for _, v, _ in items]),
            )
            weights = torch.tensor([w for _, _, w in items])
            part = torch.dot(loss, weights)
            part.backward()
            loss_sum += float(part.detach())
            divergence += float(torch.dot(kl.detach(), weights))
            max_delta = max(max_delta, float(delta.detach().abs().max()))
            clips += int(clipped.sum())
        norm = float(torch.nn.utils.clip_grad_norm_(self.parameters, 1.0, error_if_nonfinite=True))
        if not math.isfinite(norm) or max_delta > 2e-4:
            raise RuntimeError(f"unexpected on-policy log probability difference {max_delta}")
        rate = self.schedule.get_last_lr()[0]
        self.optimizer.step()
        self.schedule.step()
        return {
            "update": self.schedule.last_epoch,
            "loss": loss_sum,
            "kl": divergence,
            "gradient": norm,
            "learning_rate": rate,
            "clipped": clips,
            "max_logp_error": max_delta,
            "decisions": len(records),
            "zero_advantage": not bool(credit.any()),
        }
