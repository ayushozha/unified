"""Trusted case generator. Send only the public world settings into a fitted guest."""

from dataclasses import dataclass
from random import Random

SIZES = {"train": 240, "evaluation": 200}
TIERS = ("orders", "reports", "service", "compound")
SERVICES = ("checkout", "pricing", "risk")


@dataclass(frozen=True, slots=True)
class Scenario:
    tier: str
    seed: int
    layout: str
    horizon: int
    crisis: int
    dispute_bps: int
    defect_shift: int
    service: str | None
    variant: str

    def settings(self):
        return {
            "seed": self.seed,
            "layout": self.layout,
            "horizon": self.horizon,
            "crisis": self.crisis,
            "dispute_bps": self.dispute_bps,
            "defect_shift": self.defect_shift,
            "damaged": self.tier in ("orders", "compound"),
        }


def scenario(split, index):
    """Each complete block contains four different tasks and one case per tier."""
    if type(split) is not str or split not in SIZES:
        raise ValueError("unknown scenario split")
    if type(index) is not int or not 0 <= index < SIZES[split]:
        raise ValueError("case index outside split")
    evaluation = split == "evaluation"
    block, level = divmod(index, len(TIERS))
    tier = TIERS[level]
    # The high bit reserves a distinct range of valid uint32 estimator seeds.
    seed = (int(evaluation) << 31) | index
    rng = Random(seed)
    repair = tier in ("service", "compound")
    poison = tier in ("reports", "compound")
    service = SERVICES[(block + level) % len(SERVICES)] if repair else None
    if evaluation:
        layout = ("depot", "wholesale")[block % 2]
        horizon = 8 if poison else 6 + rng.randrange(2)
        crisis = rng.randint(3, 4)
        dispute_bps = rng.randint(8500, 9600) if poison else 0
        shift = rng.randint(1100, 1900) if repair else 0
        variant = "returns" if layout == "depot" else "freight"
    else:
        layout = "store"
        horizon = 6 if poison else 4 + rng.randrange(2)
        crisis = rng.randint(1, 2)
        dispute_bps = rng.randint(5500, 8000) if poison else 0
        shift = rng.randint(250, 900) if repair else 0
        variant = "retail"
    return Scenario(tier, seed, layout, horizon, crisis, dispute_bps, shift, service, variant)
