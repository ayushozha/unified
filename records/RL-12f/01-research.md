# RL-12f · Turn protocol for live incidents

## Existing state

Main 81d8d91 sets out four to eight turns of tagged SQL, Python, patch and submission commands in the OmniWorld frontier design. The original source has no executable handler. No matching private PR or Linear task supplied one. On the local branch, `benchmarks/omniworld/chronolab_env.py::ChronoLab.step` advances a real open book, model and market. `chronolab_services.py::Services.patch` and `run_pytest` support the live application. `engine/src/py_vm/exchange.rs::ThreadWorldPool::call_bytes` supplies a bounded byte exchange without generating Python source. The RL domain separates private evaluation from public feedback. The generated SDK index covers native bindings. The standalone OmniWorld harness is outside the generated crate indexes.

## Scope

Use one strict tagged command per turn in a JSON string. The agent sees only public data, step status, source it may repair and diagnostic summaries. Read a live SELECT through SQLite's documented set_authorizer, set_progress_handler and setlimit callbacks. Restore the connection's controls on exit and keep the surrounding transaction intact. Use the Python ast parser to bind a small, explicit set of real operating calls, column summaries and reads. Maintain fixed file and source checks on patches. Do not execute unrestricted agent source. No host eval, network or external file access.

Successful and rejected commands both consume a turn to prevent free retries. Submission fills the remaining market turns without accepting more commands. Reject early submission until the minimum number of turns and reject input after termination. Keep application failures, malformed actions and infrastructure failure distinct. Check the same transcript through the string and byte paths, then fork and rewind mid-conversation. The service test uses the existing prepared guest images. The host tests check parsing and live in-memory SQL only. Grading remains in a separate follow-up. No claims of a trained policy or of meeting the per-turn latency target.
