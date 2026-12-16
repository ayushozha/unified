//! Resolve extension imports and late-bound self exports.
use std::cell::OnceCell;
use std::sync::{Mutex, Weak};
use wasmer_engine::wasmparser::SymbolFlags;
use wasmer_engine::{Function, FunctionEnvMut, RuntimeError, Value};

/// The world owns each binding. A strong reference from the store-owned
/// callback would keep its own extension alive after the world goes away.
pub(super) fn call_export(
    mut env: FunctionEnvMut<'_, Weak<Mutex<Option<Function>>>>,
    args: &[Value],
) -> Result<Vec<Value>, RuntimeError> {
    let binding = env
        .data()
        .upgrade()
        .ok_or_else(|| RuntimeError::new("extension unloaded"))?;
    let target = binding
        .lock()
        .map_err(|_| RuntimeError::new("extension binding poisoned"))?
        .clone()
        .ok_or_else(|| RuntimeError::new("extension export unbound"))?;
    target.call(&mut env, args).map(|results| results.to_vec())
}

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

    #[test]
    fn callbacks_follow_the_owning_world() {
        use std::sync::Arc;
        use wasmer_engine::{FunctionEnv, FunctionType, Store, Type};

        let mut store = Store::default();
        let owner = Arc::new(Mutex::new(None));
        let env = FunctionEnv::new(&mut store, Arc::downgrade(&owner));
        let ty = FunctionType::new([Type::I32], [Type::I32]);
        let callback = Function::new_with_env(&mut store, &env, ty, call_export);
        let args = [Value::I32(7)];
        let unbound = callback.call(&mut store, &args).unwrap_err();
        assert!(unbound.to_string().contains("export unbound"));
        *owner.lock().expect("owner") = Some(Function::new_typed(&mut store, |n: i32| n + 1));
        assert_eq!(
            &*callback.call(&mut store, &args).unwrap(),
            &[Value::I32(8)]
        );
        drop(owner);
        let unloaded = callback.call(&mut store, &args).unwrap_err();
        assert!(unloaded.to_string().contains("extension unloaded"));
    }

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
