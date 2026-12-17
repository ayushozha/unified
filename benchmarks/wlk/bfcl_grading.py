"""Measure non-live Python call grading using known good calls and explicit abstentions."""

from board_grading import compare


def nonlive(row):
    return not row["category"].startswith("live_") and row["target"] is not None


def fields(mapping, required=()):
    def choose(v):
        if isinstance(v, dict):
            return fields(v)
        if isinstance(v, list):
            return [choose(t) for t in v]
        return v

    return {
        key: choose(next(v for v in options if v != ""))
        for key, options in mapping.items()
        if key in required or "" not in options
    }


def reference(row):
    required = {r["name"]: r["parameters"]["required"] for r in row["function"]}
    return [{key: fields(mapping, required[key]) for key, mapping in call.items()} for call in row["target"]]


def select(row, take):
    return row["category"], row["function"], row["target"], reference(row) if take else []


if __name__ == "__main__":
    import bfcl

    compare(
        "RL-28c",
        __file__,
        bfcl,
        bfcl.BUNDLE,
        select,
        "Offline Python simple, multiple, parallel and parallel multiple. Accepted alternatives are chosen from reference data, with optional fields omitted. Empty call lists provide the negative controls.",
        install=bfcl.install,
        batch=64,
        large=bfcl.BATCH,
        subset=nonlive,
    )
