//! `wasmer-replay-dataset <episodes.jsonl> <output.parquet|output.arrow> [policy version]`
use std::{ffi::OsString, fs::File, io::BufReader, path::Path, process::ExitCode};
use tempfile::NamedTempFile;
use wasmer_replay_dataset::{
    Error, Format, GroupLimits, Kind, Kinds, TrajectoryWriter, import_episodes,
};

const USAGE: &str = "usage: wasmer-replay-dataset <episodes.jsonl> \
<output.parquet|output.arrow> [policy version]";

/// Publish only a complete file, and never replace an existing one.
fn export(input: &Path, output: &Path, policy: Option<&str>) -> Result<usize, Error> {
    let format = match output.extension().and_then(|e| e.to_str()) {
        Some("parquet") => Format::Parquet,
        Some("arrow") => Format::Arrow,
        _ => return Err(Error::Input("the output must end in .parquet or .arrow")),
    };
    let kinds = Kinds {
        observation: Kind::Int32,
        action: Kind::Int32,
    };
    let folder = match output.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    let input = BufReader::new(File::open(input)?);
    let file = NamedTempFile::new_in(folder)?;
    let mut writer = TrajectoryWriter::new(file, format, kinds, GroupLimits::default())?;
    let episodes = import_episodes(input, policy, &mut writer)?;
    let file = writer.finish()?;
    file.as_file().sync_all()?;
    file.persist_noclobber(output).map_err(|e| e.error)?;
    Ok(episodes)
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (input, output, policy) = match args.as_slice() {
        [input, output] => (input, output, None),
        [input, output, policy] if policy.to_str().is_some() => (input, output, policy.to_str()),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match export(Path::new(input), Path::new(output), policy) {
        Ok(episodes) => {
            println!("{episodes} episodes");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
