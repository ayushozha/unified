//! `unified-scope`: JSON Lines on stdin and stdout; logs on stderr. See `PROTOCOL.md`.
//!
//! Environment: `UNIFIED_SCOPE_CACHE` (package and module cache), `UNIFIED_SCOPE_PACKAGES`
//! (`:`-separated local `.webc` files or package directories that win over the registry),
//! `UNIFIED_SCOPE_OFFLINE=1` (never query the registry or download).

use wasmer_sdk::{Wasmer, WasmerConfig};

#[tokio::main]
async fn main() {
    let mut config = WasmerConfig::default();
    config.cache.root = unified_scope::default_cache_dir();
    config.output_bytes = 1 << 20;
    if let Some(paths) = std::env::var_os("UNIFIED_SCOPE_PACKAGES") {
        config.registry.local_packages = std::env::split_paths(&paths).collect();
    }
    config.registry.offline = std::env::var("UNIFIED_SCOPE_OFFLINE").is_ok_and(|v| v == "1");
    let wasmer = match Wasmer::with_config(config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("unified-scope: cannot start the runtime: {e}");
            std::process::exit(1);
        }
    };
    let code = match unified_scope::serve(tokio::io::stdin(), tokio::io::stdout(), wasmer).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("unified-scope: {e}");
            1
        }
    };
    // Sandbox threads may outlive the session; the process ends with it.
    std::process::exit(code)
}
