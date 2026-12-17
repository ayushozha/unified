#[cfg(test)]
mod tests;

// Baseline translation does not carry heap values across loop edges.
fn forward(_: &mut cranelift_codegen::ir::Function) {}
