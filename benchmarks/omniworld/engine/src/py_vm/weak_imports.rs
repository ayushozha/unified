//! Use the production linker's checked flags for unresolved GOT entries only.
use std::cell::OnceCell;
use wasmer_engine::wasmparser::SymbolFlags;

pub(super) fn resolver(wasm: &[u8]) -> impl Fn(&str, &str) -> bool + '_ {
    let metadata = OnceCell::new();
    move |module, name| {
        metadata
            .get_or_init(|| wasix_dylink::Module::parse(wasm).ok())
            .as_ref()
            .is_some_and(|image| {
                image.imports().iter().any(|entry| {
                    entry.module == module
                        && entry.name == name
                        && entry.flags.contains(SymbolFlags::BINDING_WEAK)
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A dylink.0 memory section followed by import flags for env.f.
    fn image(flags: &str) -> Vec<u8> {
        let wat = format!(
            r#"(module
          (@custom "dylink.0" "\01\04\00\00\00\00" "{flags}")
          (import "GOT.func" "f" (global (mut i32))))"#
        );
        wasmer_engine::wat2wasm(wat.as_bytes())
            .expect("fixture")
            .into_owned()
    }

    #[test]
    fn weak_only_with_matching_metadata() {
        let binary = image(r"\04\08\01\03env\01f\11");
        let weak = resolver(&binary);
        assert!(weak("GOT.func", "f"));
        assert!(!weak("GOT.func", "g"));
        assert!(!weak("GOT.mem", "f"));
        assert!(!weak("env", "f"));
    }

    #[test]
    fn missing_strong_and_ambiguous_never_bind_to_zero() {
        for flags in [
            "",
            r"\04\08\01\03env\01f\10",
            r"\04\14\02\03env\01f\11\08GOT.func\01f\10",
        ] {
            assert!(!resolver(&image(flags))("GOT.func", "f"));
        }
        assert!(!resolver(b"invalid")("GOT.func", "f"));
    }
}
