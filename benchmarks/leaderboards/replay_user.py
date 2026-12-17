"""Simulator messages come from the private driver. Never call a live provider."""

from enum import Enum


class UserStrategy(Enum):
    LLM = "llm"


class Transcript:
    reply = None

    def step(self, content):
        if not isinstance(self.reply, str):
            raise TypeError("missing simulator message")
        reply, self.reply = self.reply, None
        return reply

    def get_total_cost(self):
        # Provider costs are outside transcript replay.
        return 0.0


def load_user(*, user_strategy, model, provider):
    return Transcript()
