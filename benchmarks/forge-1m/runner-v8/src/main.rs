#[path = "../../src_shared/forge_runner.rs"]
mod forge_runner;

fn main() {
    forge_runner::run_main("wasmer-8.0.0-alpha.2-next");
}
