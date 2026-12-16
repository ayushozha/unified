//! The ABI descriptor: the custom section (`wasixv2.abi`) in which a module declares which
//! version of the guest-memory and guest-export contracts it speaks (`abi-descriptor` in the
//! canonical WIT). A module without one speaks version 1 with no flags.

use wlk_abi::{AbiDescriptor, AbiVersion, GuestLayout};

/// Why a module's ABI descriptor is refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DescriptorError {
    #[error("more than one `{section}` section")]
    Duplicate { section: &'static str },
    #[error("the ABI descriptor is {len} bytes, shorter than {min}")]
    Short { len: usize, min: usize },
    #[error("the ABI descriptor's size {size} exceeds its section ({len} bytes)")]
    Truncated { size: u32, len: usize },
    #[error("the ABI descriptor has nonzero bytes past the fields this host knows")]
    UnknownFields,
    #[error("unknown ABI version {0}")]
    UnknownVersion(u32),
    #[error("the module requires unknown ABI features {0:#x}")]
    UnknownRequired(u64),
}

/// `required` bits this host implements; version 1 defines none.
const KNOWN_REQUIRED: u64 = 0;

/// Checks the contents of every `section` custom section of a module: at most one, well formed,
/// of a known version and without unknown required features.
pub fn check<'a>(
    section: &'static str,
    mut contents: impl Iterator<Item = &'a [u8]>,
) -> Result<(), DescriptorError> {
    let Some(bytes) = contents.next() else {
        return Ok(());
    };
    if contents.next().is_some() {
        return Err(DescriptorError::Duplicate { section });
    }
    let min = AbiDescriptor::SIZE;
    let Some(d) = AbiDescriptor::read_from(bytes) else {
        return Err(DescriptorError::Short {
            len: bytes.len(),
            min,
        });
    };
    let size = d.size as usize;
    if size < min {
        return Err(DescriptorError::Short { len: size, min });
    }
    if size > bytes.len() {
        return Err(DescriptorError::Truncated {
            size: d.size,
            len: bytes.len(),
        });
    }
    // A later version may define the fields past this one's, so the version comes first.
    if d.version != AbiVersion::WASIXV2_ABI_VERSION_1.0 {
        return Err(DescriptorError::UnknownVersion(d.version));
    }
    if bytes[min..size].iter().any(|b| *b != 0) {
        return Err(DescriptorError::UnknownFields);
    }
    if d.required & !KNOWN_REQUIRED != 0 {
        return Err(DescriptorError::UnknownRequired(
            d.required & !KNOWN_REQUIRED,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECTION: &str = "wasixv2.abi";

    fn descriptor(size: u32, version: u32, required: u64, optional: u64) -> Vec<u8> {
        let mut out = vec![0; AbiDescriptor::SIZE];
        AbiDescriptor {
            size,
            version,
            required,
            optional,
        }
        .write_to(&mut out);
        out
    }

    #[test]
    fn descriptors() {
        let v1 = descriptor(24, 1, 0, 0);
        let mut longer = descriptor(32, 1, 0, 0);
        longer.extend([0; 8]);
        let mut nonzero_tail = descriptor(32, 1, 0, 0);
        nonzero_tail.extend([0, 0, 0, 1, 0, 0, 0, 0]);
        let mut trailing_section_bytes = descriptor(24, 1, 0, 0);
        trailing_section_bytes.extend([0xff; 4]);
        type Case<'a> = (&'a [&'a [u8]], Result<(), DescriptorError>);
        let cases: &[Case] = &[
            (&[], Ok(())),
            (&[&v1], Ok(())),
            (&[&descriptor(24, 1, 0, u64::MAX)], Ok(())),
            (&[&longer], Ok(())),
            (&[&trailing_section_bytes], Ok(())),
            (
                &[&v1, &v1],
                Err(DescriptorError::Duplicate { section: SECTION }),
            ),
            (
                &[&v1[..20]],
                Err(DescriptorError::Short { len: 20, min: 24 }),
            ),
            (
                &[&descriptor(16, 1, 0, 0)],
                Err(DescriptorError::Short { len: 16, min: 24 }),
            ),
            (
                &[&descriptor(32, 1, 0, 0)],
                Err(DescriptorError::Truncated { size: 32, len: 24 }),
            ),
            (&[&nonzero_tail], Err(DescriptorError::UnknownFields)),
            (
                &[&descriptor(24, 2, 0, 0)],
                Err(DescriptorError::UnknownVersion(2)),
            ),
            (
                &[&descriptor(24, 1, 0x4, 0)],
                Err(DescriptorError::UnknownRequired(0x4)),
            ),
        ];
        for (sections, expected) in cases {
            assert_eq!(
                &check(SECTION, sections.iter().copied()),
                expected,
                "{sections:?}"
            );
        }
    }
}
