#!/usr/bin/env bash
set -euo pipefail

# Installs the hard pre-push guard in the active repository or git worktree
GIT_COMMON_DIR="$(git rev-parse --git-common-dir)"
HOOKS_DIR="$GIT_COMMON_DIR/hooks"
mkdir -p "$HOOKS_DIR"

cat > "$HOOKS_DIR/pre-push" <<'EOF'
#!/usr/bin/env bash
remote_name="$1"
remote_url="$2"
if [[ "$remote_url" != *"ayushozha/unified"* ]]; then
  echo "FATAL: Refusing push to '$remote_url' ($remote_name). Only 'ayushozha/unified' is permitted." >&2
  exit 1
fi
EOF
chmod +x "$HOOKS_DIR/pre-push"

# Verify no remote points to wasmerio/*
if git remote -v | grep -qi "wasmerio/"; then
  echo "FATAL: Found forbidden wasmerio/* git remote! Remove it immediately." >&2
  exit 1
fi

echo "[git-guard] Verified: only ayushozha/unified remote allowed; pre-push hook active at $HOOKS_DIR/pre-push"
