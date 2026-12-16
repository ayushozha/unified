# mem-001: Upstream Isolation & Atomic Revertable PRs

- **Rule:** Never add a `wasmerio/*` remote, push to `wasmerio/*`, or open a PR on `wasmerio/*`.
- **Remote:** `https://github.com/ayushozha/unified.git` enforced by `.git/hooks/pre-push` (`./scripts/install_git_guards.sh`).
- **PR Granularity:** One sub-feature (`CHK-02`, `ENG-16a`, etc.) per PR, with 4–6 granular commits (`research -> feat -> test -> bench/blast-radius -> memory`) merged with `--merge` so `git revert -m 1 <sha>` reverts any single sub-feature cleanly.
