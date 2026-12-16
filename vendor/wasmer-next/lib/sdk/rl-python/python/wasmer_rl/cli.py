"""Offline replay of recorded scalar environment runs."""

import argparse
import json
from pathlib import Path

from . import Program


def main(argv=None):
    parser = argparse.ArgumentParser(prog="wasmer-rl")
    commands = parser.add_subparsers(required=True)
    verify = commands.add_parser("verify-parity", help="compare local JSONL episodes with a Wasm guest")
    verify.add_argument("module", type=Path)
    verify.add_argument("episodes", type=Path)
    verify.add_argument("--expect-runs", type=int)
    verify.add_argument("--pages", type=int)
    verify.add_argument("--fuel", type=int)
    args = parser.parse_args(argv)
    try:
        program = Program(args.module.read_bytes(), pages=args.pages, fuel=args.fuel)
        report = program.verify_parity(args.episodes, expected_runs=args.expect_runs)
    except (OSError, ValueError, RuntimeError, OverflowError) as error:
        parser.error(str(error))
    print(report)
    return int(json.loads(report)["failed"] != 0)


if __name__ == "__main__":
    raise SystemExit(main())
