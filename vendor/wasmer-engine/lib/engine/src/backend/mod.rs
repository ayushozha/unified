//! This submodule has the concrete definitions for all the available implenters of the WebAssembly
//! types needed to create a runtime.

#[cfg(feature = "sys")]
pub mod sys;

// The `v8` backend has not been brought under the `unused` lints that the
// rest of the crate keeps yet.
#[cfg(feature = "v8")]
#[allow(unused)]
pub mod v8;

#[cfg(feature = "js")]
pub mod js;

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// An enumeration over all the supported runtimes.
pub enum BackendKind {
    #[cfg(feature = "cranelift")]
    /// The `cranelift` runtime.
    Cranelift,

    #[cfg(feature = "llvm")]
    /// The `llvm` runtime.
    LLVM,

    #[cfg(feature = "singlepass")]
    /// The `singlepass` runtime.
    Singlepass,

    #[cfg(feature = "sys")]
    /// The sys `headless` runtime.
    Headless,

    #[cfg(feature = "v8")]
    /// The `v8` runtime.
    V8,

    #[cfg(feature = "js")]
    /// The `js` runtime.
    Js,
}

impl Default for BackendKind {
    // Canonical compiler priority order across `wasmer-engine`, `wasmer-c-api`, and `wasmer-cli`
    // (`ENG-06`): Cranelift > LLVM > Singlepass > Headless (matching `get_default_compiler_config`).
    #[allow(unreachable_code)]
    fn default() -> Self {
        #[cfg(feature = "sys-default")]
        {
            #[cfg(feature = "cranelift")]
            {
                return Self::Cranelift;
            }
            #[cfg(feature = "llvm")]
            {
                return Self::LLVM;
            }
            #[cfg(feature = "singlepass")]
            {
                return Self::Singlepass;
            }
            return Self::Headless;
        }

        #[cfg(feature = "v8-default")]
        {
            return Self::V8;
        }

        #[cfg(feature = "js-default")]
        {
            return Self::Js;
        }

        #[cfg(feature = "sys")]
        {
            #[cfg(feature = "cranelift")]
            {
                return Self::Cranelift;
            }
            #[cfg(feature = "llvm")]
            {
                return Self::LLVM;
            }
            #[cfg(feature = "singlepass")]
            {
                return Self::Singlepass;
            }
            return Self::Headless;
        }

        #[cfg(feature = "v8")]
        {
            return Self::V8;
        }

        #[cfg(feature = "js")]
        {
            return Self::Js;
        }

        panic!("No runtime enabled!")
    }
}

#[cfg(test)]
mod tests {
    use super::BackendKind;

    #[test]
    #[cfg(feature = "cranelift")]
    fn default_backend_prefers_cranelift() {
        assert_eq!(BackendKind::default(), BackendKind::Cranelift);
    }

    #[test]
    #[cfg(all(
        feature = "sys",
        feature = "singlepass",
        not(feature = "cranelift"),
        not(feature = "llvm"),
        not(feature = "v8-default"),
        not(feature = "js-default")
    ))]
    fn default_backend_falls_back_to_singlepass_when_only_singlepass_enabled() {
        assert_eq!(BackendKind::default(), BackendKind::Singlepass);
    }

    #[test]
    #[cfg(all(feature = "cranelift", feature = "singlepass"))]
    fn cranelift_supports_simd_while_singlepass_reports_scalar_only() {
        let target = wasmer_types::target::Target::default();
        let cl = crate::Engine::supported_features_for_backend(&BackendKind::Cranelift, &target);
        let sp = crate::Engine::supported_features_for_backend(&BackendKind::Singlepass, &target);
        assert!(cl.simd, "Cranelift must advertise SIMD128 support");
        assert!(
            !sp.simd,
            "Singlepass does not implement SIMD128 operators and must not advertise simd=true"
        );
    }
}
