"""Trusted source generator. Pass only the active versions into an episode."""

from chronolab_contract import APP, SIGNATURES

BODIES = {
    "checkout": "unit_cents * units",
    "pricing": "cost_cents + margin_cents",
    "risk": "score < threshold",
}

# Each split has a different physical schema and different faulty calculations.
FAULTS = {
    "retail": ("unit_cents + units", "cost_cents - margin_cents", "score >= threshold"),
    "returns": ("unit_cents * (units - 1)", "cost_cents + margin_cents // 2", "score * 2 < threshold"),
    "freight": ("unit_cents", "cost_cents + margin_cents * 2", "score < threshold * 2"),
}


def sources(case):
    active = {}
    for service, fault in zip(SIGNATURES, FAULTS[case.variant], strict=True):
        expression = fault if service == case.service else BODIES[service]
        active[f"{APP}/{service}.py"] = f"def {SIGNATURES[service]}:\n    return {expression}\n"
    return active
