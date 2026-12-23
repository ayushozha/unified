//! The log file: a header, then batches. A batch is written only after the one
//! before it was flushed, so a crash can damage only the last batch.
use crate::{Key, MAX_COMMIT, MAX_TTL, durable::OpenError};
use bincode::{
    Decode, Encode,
    config::{Configuration, Limit, standard},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use wlk_record::ledger::{SyncPolicy, sync, sync_parent};

const LOG: &str = "state.log";
const COMPACTING: &str = "state.log.tmp";

/// `magic | u64 floor | sha256`. Bytes below `floor` were complete and flushed
/// before the file was put in place, so no crash explains damage there.
const FILE_MAGIC: [u8; 8] = *b"WLKS\x01\0\0\0";
const FILE_HEADER: usize = 8 + 8 + DIGEST;

/// `magic | u32 length | u64 index | u64 revision | sha256(payload) | sha256(header)`.
const BATCH_MAGIC: [u8; 4] = *b"WLKB";
const BATCH_FIELDS: usize = 4 + 4 + 8 + 8 + DIGEST;
pub(crate) const BATCH_HEADER: usize = BATCH_FIELDS + DIGEST;
const DIGEST: usize = 32;

/// Largest payload of one batch.
pub(crate) const MAX_BATCH: usize = 4 * MAX_COMMIT;
/// Logs smaller than this are never compacted.
const COMPACT_MIN: u64 = 4 << 20;
/// Storage writes this much at once, so a lost write leaves an all-zero sector.
const SECTOR: u64 = 512;

const DECODE: Configuration<
    bincode::config::LittleEndian,
    bincode::config::Varint,
    Limit<MAX_BATCH>,
> = standard().with_limit::<MAX_BATCH>();

/// One change as it is stored. Changes are already checked when written.
#[derive(Clone, Debug, Encode, Decode)]
pub(crate) enum Op {
    Put {
        key: Key,
        version: u64,
        value: Arc<[u8]>,
    },
    Delete {
        key: Key,
    },
    Acquire {
        key: Key,
        owner: Arc<str>,
        token: u64,
        ttl: Duration,
    },
    Release {
        key: Key,
    },
}

/// Append `op` to a batch buffer that starts with room for the header.
pub(crate) fn encode(op: &Op, batch: &mut Vec<u8>) -> io::Result<()> {
    bincode::encode_into_std_write(op, batch, standard())
        .map(drop)
        .map_err(io::Error::other)
}

fn digest(bytes: &[u8]) -> [u8; DIGEST] {
    Sha256::digest(bytes).into()
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut n = [0; 8];
    n.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(n)
}

struct BatchHeader {
    len: usize,
    index: u64,
    revision: u64,
    payload: [u8; DIGEST],
}

impl BatchHeader {
    /// Fill in the header at the start of `batch`.
    fn seal(batch: &mut [u8], index: u64, revision: u64) {
        let (header, payload) = batch.split_at_mut(BATCH_HEADER);
        header[..4].copy_from_slice(&BATCH_MAGIC);
        header[4..8].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        header[8..16].copy_from_slice(&index.to_le_bytes());
        header[16..24].copy_from_slice(&revision.to_le_bytes());
        header[24..BATCH_FIELDS].copy_from_slice(&digest(payload));
        let sum = digest(&header[..BATCH_FIELDS]);
        header[BATCH_FIELDS..].copy_from_slice(&sum);
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        let header = bytes.get(..BATCH_HEADER)?;
        if header[..4] != BATCH_MAGIC || header[BATCH_FIELDS..] != digest(&header[..BATCH_FIELDS]) {
            return None;
        }
        let mut len = [0; 4];
        len.copy_from_slice(&header[4..8]);
        let mut payload = [0; DIGEST];
        payload.copy_from_slice(&header[24..BATCH_FIELDS]);
        Some(Self {
            len: u32::from_le_bytes(len) as usize,
            index: u64_at(header, 8),
            revision: u64_at(header, 16),
            payload,
        })
    }
}

/// The open log. Its cursor is always at the end.
pub(crate) struct Log {
    path: PathBuf,
    pub file: File,
    policy: SyncPolicy,
    len: u64,
    next_index: u64,
    compact_at: u64,
}

pub(crate) struct Loaded {
    pub log: Log,
    pub revision: u64,
    /// Bytes of a torn last batch that were removed.
    pub torn: u64,
    pub created: bool,
}

impl Log {
    /// Open or create the log in `dir` and pass every stored change to `visit`.
    pub fn open(
        dir: &Path,
        policy: SyncPolicy,
        mut visit: impl FnMut(Op),
    ) -> Result<Loaded, OpenError> {
        let path = dir.join(LOG);
        let file = match OpenOptions::new().read(true).write(true).open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut log = Self::write_compacted(&path, policy, 0, std::iter::empty())?;
                log.install()?;
                return Ok(Loaded {
                    log,
                    revision: 0,
                    torn: 0,
                    created: true,
                });
            }
            Err(e) => return Err(e.into()),
        };
        let total = file.metadata()?.len();
        let floor = read_file_header(&file, total)?;
        let mut log = Self {
            path,
            file,
            policy,
            len: FILE_HEADER as u64,
            next_index: 0,
            compact_at: compact_at(floor),
        };
        let (mut reader, mut revision) = (BufReader::new(&log.file), 0);
        let mut payload = Vec::new();
        let mut damaged = false;
        while log.len < total {
            let rest = total - log.len;
            let mut header = [0; BATCH_HEADER];
            if rest < BATCH_HEADER as u64 {
                damaged = true;
                break;
            }
            reader.read_exact(&mut header)?;
            let Some(header) = BatchHeader::parse(&header) else {
                damaged = true;
                break;
            };
            let corrupt = OpenError::Corrupt { offset: log.len };
            if header.index != log.next_index
                || header.revision < revision
                || header.len > MAX_BATCH
            {
                return Err(corrupt);
            }
            if rest < (BATCH_HEADER + header.len) as u64 {
                damaged = true;
                break;
            }
            payload.resize(header.len, 0);
            reader.read_exact(&mut payload)?;
            if digest(&payload) != header.payload {
                damaged = true;
                break;
            }
            let mut at = 0;
            while at < payload.len() {
                match bincode::decode_from_slice(&payload[at..], DECODE) {
                    Ok((Op::Acquire { ttl, .. }, _)) if ttl > MAX_TTL => return Err(corrupt),
                    Ok((op, used)) => {
                        visit(op);
                        at += used;
                    }
                    Err(_) => return Err(corrupt),
                }
            }
            revision = header.revision;
            log.next_index += 1;
            log.len += (BATCH_HEADER + header.len) as u64;
        }
        let torn = total - log.len;
        if log.len < floor || (damaged && !is_torn(&log.file, log.len, total, log.next_index)?) {
            return Err(OpenError::Corrupt { offset: log.len });
        }
        if torn > 0 {
            log.file.set_len(log.len)?;
        }
        log.file.seek(SeekFrom::Start(log.len))?;
        // A writer killed between its write and its flush leaves a batch that
        // nobody was told is durable. Flush, so all that is reported now is.
        sync(&log.file, policy)?;
        Ok(Loaded {
            log,
            revision,
            torn,
            created: false,
        })
    }

    /// Write and flush one batch. After an error the file is in an unknown
    /// state and must be reopened.
    pub fn append(&mut self, batch: &mut [u8], revision: u64) -> io::Result<()> {
        self.write(batch, revision)?;
        sync(&self.file, self.policy)
    }

    fn write(&mut self, batch: &mut [u8], revision: u64) -> io::Result<()> {
        BatchHeader::seal(batch, self.next_index, revision);
        self.file.write_all(batch)?;
        self.next_index += 1;
        self.len += batch.len() as u64;
        Ok(())
    }

    pub fn wants_compaction(&self) -> bool {
        self.len >= self.compact_at
    }

    /// Replace the log with one that holds only `live`. If the new file cannot
    /// be written the old one stays in use. An error means the store cannot
    /// tell which file is in place, so it must be reopened.
    pub fn compact(&mut self, revision: u64, live: impl Iterator<Item = Op>) -> io::Result<()> {
        match Self::write_compacted(&self.path, self.policy, revision, live) {
            Ok(mut new) => {
                new.install()?;
                *self = new;
            }
            // Most likely a full disk. Try again once the log has doubled.
            Err(_) => {
                let _ = fs::remove_file(self.path.with_file_name(COMPACTING));
                self.compact_at = self.len * 2;
            }
        }
        Ok(())
    }

    fn write_compacted(
        path: &Path,
        policy: SyncPolicy,
        revision: u64,
        live: impl Iterator<Item = Op>,
    ) -> io::Result<Self> {
        let file = OpenOptions::new()
            .write(true)
            .read(true)
            .create(true)
            .truncate(true)
            .open(path.with_file_name(COMPACTING))?;
        let mut log = Self {
            path: path.to_path_buf(),
            file,
            policy,
            len: FILE_HEADER as u64,
            next_index: 0,
            compact_at: 0,
        };
        log.file.write_all(&[0; FILE_HEADER])?;
        let mut batch = vec![0; BATCH_HEADER];
        for op in live {
            encode(&op, &mut batch)?;
            if batch.len() >= MAX_COMMIT {
                log.write(&mut batch, revision)?;
                batch.truncate(BATCH_HEADER);
            }
        }
        // Even an empty last batch matters: it carries the revision.
        log.write(&mut batch, revision)?;
        let mut header = Vec::with_capacity(FILE_HEADER);
        header.extend_from_slice(&FILE_MAGIC);
        header.extend_from_slice(&log.len.to_le_bytes());
        header.extend_from_slice(&digest(&header));
        log.file.rewind()?;
        log.file.write_all(&header)?;
        log.file.seek(SeekFrom::Start(log.len))?;
        sync(&log.file, policy)?;
        log.compact_at = compact_at(log.len);
        Ok(log)
    }

    /// Put a file made by [`Self::write_compacted`] in place.
    fn install(&mut self) -> io::Result<()> {
        fs::rename(self.path.with_file_name(COMPACTING), &self.path)?;
        match self.policy {
            SyncPolicy::None => Ok(()),
            _ => sync_parent(&self.path),
        }
    }
}

/// Compact when the changes since the last compaction outweigh its result.
/// The work is then a constant factor of what was written anyway.
fn compact_at(floor: u64) -> u64 {
    (floor * 2).max(COMPACT_MIN)
}

fn read_file_header(mut file: &File, total: u64) -> Result<u64, OpenError> {
    let mut header = [0; FILE_HEADER];
    if total < FILE_HEADER as u64 {
        return Err(OpenError::Corrupt { offset: total });
    }
    file.read_exact(&mut header)?;
    if header[..8] != FILE_MAGIC {
        return Err(OpenError::Unsupported);
    }
    if header[16..] != digest(&header[..16]) {
        return Err(OpenError::Corrupt { offset: 0 });
    }
    Ok(u64_at(&header, 8))
}

/// Whether a crash explains the damage in the batch at `at`: it is the last
/// one, and it is either cut short or missing a sector that was never written.
/// Anything else is damage to data that callers were told is safe.
fn is_torn(mut file: &File, at: u64, total: u64, index: u64) -> io::Result<bool> {
    if total - at > (BATCH_HEADER + MAX_BATCH) as u64 {
        return Ok(false);
    }
    let mut tail = Vec::new();
    file.seek(SeekFrom::Start(at))?;
    file.read_to_end(&mut tail)?;
    let frame = match BatchHeader::parse(&tail) {
        Some(header) => BATCH_HEADER + header.len,
        None => {
            let later = tail
                .windows(BATCH_HEADER)
                .filter(|w| w.starts_with(&BATCH_MAGIC))
                .filter_map(BatchHeader::parse)
                .any(|h| h.index > index);
            if later {
                return Ok(false);
            }
            BATCH_HEADER
        }
    };
    if tail.len() < frame {
        return Ok(true);
    }
    if BatchHeader::parse(&tail).is_some() && tail.len() > frame {
        return Ok(false);
    }
    // Compare against sectors of the file, not of the batch.
    let first = ((SECTOR - at % SECTOR) as usize).min(frame);
    let (first, rest) = tail[..frame].split_at(first);
    Ok(std::iter::once(first)
        .chain(rest.chunks(SECTOR as usize))
        .any(|sector| sector.iter().all(|b| *b == 0)))
}
