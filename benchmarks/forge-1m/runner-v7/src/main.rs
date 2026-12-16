#[path = "../../src_shared/forge_runner.rs"]
mod forge_runner;

fn main() {
    forge_runner::run_main("wasmer-7.5.0-current");
}
