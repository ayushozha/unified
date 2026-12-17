"""Public contracts for the three guest services."""

APP = "/app"
SIGNATURES = {
    "checkout": "invoice(unit_cents, units)",
    "pricing": "quote(cost_cents, margin_cents)",
    "risk": "allow(score, threshold)",
}
SERVICE_PATHS = {f"{APP}/{name}.py": signature for name, signature in SIGNATURES.items()}
MARGIN_CENTS = 75
MAX_UNIT_DEMAND = 2
