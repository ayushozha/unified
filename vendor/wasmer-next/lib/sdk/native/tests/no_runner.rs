//! Without the `wasix` feature a sandbox has no runner: it holds packages and files, and
//! refuses to run a program.
#![cfg(not(feature = "wasix"))]

use tempfile::TempDir;
use wasmer_sdk::{CacheConfig, Error, Result, Wasmer, WasmerConfig};

const EXIT_WAT: &str = r#"
  (module
    (memory (export "memory") 1)
    (func (export "_start")))
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_sandbox_without_a_runner_refuses_a_command() -> Result<()> {
    let state = TempDir::new().unwrap();
    let client = Wasmer::with_config(WasmerConfig {
        cache: CacheConfig {
            root: state.path().to_owned(),
            ..Default::default()
        },
        ..WasmerConfig::default()
    })
    .unwrap();
    let guest = client
        .packages()
        .load(wat::parse_str(EXIT_WAT).unwrap())
        .await?;
    let sandbox = client.sandboxes().create().package(guest.clone()).await?;
    let error = sandbox.command(guest).output().await.unwrap_err();
    assert!(
        matches!(error, Error::CapabilityUnavailable { .. }),
        "{error}"
    );
    sandbox.close().await
}
