/// Gives a type from `bitflags::bitflags!` the `Debug` output, and with
/// `serde` the `{ "bits": N }` serde form, that the bitflags 1 macro generated
/// for these types, so that formatting and serialization stay as they were.
macro_rules! bitflags_v1_compat {
    ($name:ident : $bits:ty) => {
        impl core::fmt::Debug for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                if self.is_empty() {
                    f.write_str("(empty)")
                } else {
                    bitflags::parser::to_writer(self, f)
                }
            }
        }
    };
    ($name:ident : $bits:ty, serde) => {
        bitflags_v1_compat!($name: $bits);

        #[cfg(feature = "enable-serde")]
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                use serde::ser::SerializeStruct;
                let mut state = serializer.serialize_struct(stringify!($name), 1)?;
                state.serialize_field("bits", &self.bits())?;
                state.end()
            }
        }

        #[cfg(feature = "enable-serde")]
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> Result<Self, D::Error> {
                #[derive(serde::Deserialize)]
                struct Bits {
                    bits: $bits,
                }
                let Bits { bits } = Bits::deserialize(deserializer)?;
                Ok(Self::from_bits_retain(bits))
            }
        }
    };
}

#[allow(unused_imports)]
pub(crate) mod bindings;
pub(crate) mod bindings_manual;
pub use self::bindings::*;
pub use bindings_manual::*;

mod wasix_manual;
pub use wasix_manual::*;
