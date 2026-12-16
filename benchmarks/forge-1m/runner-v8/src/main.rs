#[path = "../../src_shared/forge_runner.rs"]
mod forge_runner;

fn main() {
    forge_runner::run_main(&format!("wasmer-{}-next", wasmer_types::VERSION));
}
