import os
from pathlib import Path

import pytest


@pytest.fixture(scope="session")
def fixtures():
    return Path(
        os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files")
    )


@pytest.fixture(scope="session")
def cache():
    return Path(os.environ["WASMER_RL_WHEELS"])
