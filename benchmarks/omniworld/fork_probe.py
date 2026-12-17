"""Exercise the same guest state probe in the native reference process."""

import hashlib


def fork_state(env):
    if not env.con.in_transaction or env.bankrupt:
        raise ValueError("expected an active world with an open transaction")
    with open(env.hedge_path, "rb") as hedge, open(env.audit_path, "rb") as audit:
        state = (
            tuple(env.con.iterdump()),
            env.step_num,
            env.last_wave,
            env.rng.getstate(),
            env.obs_vec.tobytes(),
            hedge.read(),
            audit.read(),
        )
    return hashlib.sha256(repr(state).encode()).hexdigest()
