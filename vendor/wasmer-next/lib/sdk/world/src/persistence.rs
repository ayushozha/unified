use super::{Episode, Error, World};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    sync::Arc,
};
use tempfile::NamedTempFile;
use wasmer::{CheckpointCompression, WorldCheckpointArchive, WorldSlot};

mod periodic;
pub use periodic::Checkpointed;
mod recovery;
mod suspend;
pub use suspend::{SuspendedWorld, TransitionError};

fn invalid(reason: &str) -> Error {
    Error::Checkpoint(reason.to_owned())
}

impl World {
    /// Save a compressed WCHK archive to a trusted local directory.
    /// Publish by atomic replacement after syncing the temporary file.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), Error> {
        self.write_checkpoint(path.as_ref(), true)
    }

    /// Save a checkpoint without replacing an existing file.
    pub fn save_new(&self, path: impl AsRef<Path>) -> Result<(), Error> {
        self.write_checkpoint(path.as_ref(), false)
    }

    fn stage_checkpoint(&self, dir: &Path) -> Result<(NamedTempFile, [u8; 32]), Error> {
        let runtime = &self.program.0;
        let archive = self
            .image
            .save_checkpoint(&runtime.engine, CheckpointCompression::Lz4Fast, |_| {
                let mut ctx = runtime.identity.to_vec();
                ctx.extend(self.episode.number.to_le_bytes());
                ctx.push(u8::from(self.episode.done));
                Ok(ctx)
            })
            .map_err(Error::Checkpoint)?;
        let mut file = NamedTempFile::new_in(dir)?;
        file.write_all(archive.as_bytes())?;
        file.as_file().sync_all()?;
        Ok((file, archive.header().archive_blake3_digest))
    }

    fn write_checkpoint(&self, path: &Path, replace: bool) -> Result<(), Error> {
        let (file, _) = self.stage_checkpoint(path.parent().unwrap_or(Path::new(".")))?;
        if replace {
            file.persist(path)
        } else {
            file.persist_noclobber(path)
        }
        .map_err(|e| e.error)?;
        Ok(())
    }

    /// Restore trusted local data from the same program and configuration.
    /// Checksums detect corruption. They do not authenticate the file producer.
    pub fn restore(&mut self, path: impl AsRef<Path>) -> Result<(), Error> {
        self.restore_checked(path.as_ref(), None)
    }

    fn restore_checked(&mut self, path: &Path, expected: Option<[u8; 32]>) -> Result<(), Error> {
        let runtime = &self.program.0;
        let template = &runtime.start;
        let group = template.group();
        // Each serialized global needs 21 bytes. Allow room for the fixed header,
        // LZ4 framing, sparse indices and the versioned SDK context.
        let globals = group
            .instance_globals()
            .iter()
            .map(|g| g.entries().len())
            .sum::<usize>();
        let metadata_limit = 65_536usize.saturating_add(globals.saturating_mul(32));
        // Snapshots reserve only their committed pages. A later snapshot can
        // legitimately exceed the initial image after a guest memory.grow.
        let cap = wasmer::Pages::try_from_pages(runtime.limits.pages)
            .map_err(|_| invalid("page cap exceeds wasm32"))?;
        let limit = cap
            .bytes()
            .0
            .saturating_add(metadata_limit)
            .saturating_mul(2);
        let file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > limit as u64 {
            return Err(invalid(
                "expected a regular file within the configured limit",
            ));
        }
        let mut bytes = Vec::new();
        file.take((limit as u64).saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() > limit {
            return Err(invalid("file grew beyond the configured limit"));
        }
        let archive = WorldCheckpointArchive::from_bytes_with_metadata_limit(bytes, metadata_limit)
            .map_err(Error::Checkpoint)?;
        let header = archive.header();
        if expected.is_some_and(|digest| digest != header.archive_blake3_digest) {
            return Err(invalid("suspended world checkpoint was replaced"));
        }
        let max_pages = runtime
            .module
            .info()
            .memories
            .values()
            .next()
            .and_then(|m| m.maximum())
            .unwrap_or(cap)
            .min(cap);
        if header.used_pages < template.used_pages()
            || header.used_pages > max_pages
            || header.reservation_pages > cap
            || header.instance_signatures.len() != group.instance_count()
            || !header.table_sizes.is_empty()
        {
            return Err(invalid("checkpoint layout differs from the active program"));
        }
        let mut episode = Episode::default();
        let image = WorldSlot::restore_checkpoint(&archive, &runtime.engine, None, |ctx| {
            let context = ctx
                .strip_prefix(&runtime.identity)
                .ok_or_else(|| "program or limits differ".to_string())?;
            let (done, position) = context.split_last().ok_or("missing episode state")?;
            episode.done = match done {
                0 => false,
                1 => true,
                _ => return Err("invalid stop flag".into()),
            };
            episode.number =
                u64::from_le_bytes(position.try_into().map_err(|_| "invalid position")?);
            Ok(())
        })
        .map_err(Error::Checkpoint)?;
        let saved = image.group();
        if saved.instance_function_counts() != group.instance_function_counts()
            || saved
                .instance_globals()
                .iter()
                .zip(group.instance_globals())
                .any(|(a, b)| {
                    a.module_global_count() != b.module_global_count()
                        || !a
                            .entries()
                            .iter()
                            .map(|e| (e.0, e.1))
                            .eq(b.entries().iter().map(|e| (e.0, e.1)))
                })
        {
            return Err(invalid("function or global layout mismatch"));
        }
        self.image = Arc::new(image);
        self.episode = episode;
        Ok(())
    }
}
