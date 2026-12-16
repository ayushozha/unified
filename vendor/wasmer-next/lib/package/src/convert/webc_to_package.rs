use std::path::{Component, Path, PathBuf};

use wasmer_config::package::ModuleReference;

use webc::{Container, PathSegments, Volume};

use super::ConversionError;

/// Split a volume name or host path from an untrusted container into
/// relative path segments, ignoring a leading root.
fn relative_segments<'a>(kind: &str, name: &'a str) -> Result<Vec<&'a str>, ConversionError> {
    let mut segments = Vec::new();
    for component in Path::new(name).components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            // Joining reparses each segment and can recognize a Windows drive prefix.
            Component::Normal(segment) if Path::new(segment).file_name() == Some(segment) => {
                segments.push(
                    segment
                        .to_str()
                        .expect("components of a &str are valid UTF-8"),
                );
            }
            Component::Normal(_) | Component::ParentDir | Component::Prefix(_) => {
                return Err(ConversionError::msg(format!(
                    "{kind} '{name}' would be written outside the output directory"
                )));
            }
        }
    }
    Ok(segments)
}

/// Whether a name from an untrusted container is a single file name.
fn is_plain_file_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(n)), None) if n == name
    )
}

/// Check that an atom name from an untrusted container is a single file name.
fn atom_file_name(name: &str) -> Result<&str, ConversionError> {
    if is_plain_file_name(name) {
        Ok(name)
    } else {
        Err(ConversionError::msg(format!(
            "atom name '{name}' is not a plain file name"
        )))
    }
}

/// Check that every entry in a volume from an untrusted container is a
/// single file name, before the volume is unpacked.
fn check_volume_entries(volume: &Volume, volume_name: &str) -> Result<(), ConversionError> {
    let mut dirs = vec![PathSegments::ROOT];
    while let Some(dir) = dirs.pop() {
        for (name, _, metadata) in volume.read_dir(&dir).unwrap_or_default() {
            let path = dir.join(name.clone());
            // Backslashes and colons are separators and prefixes on Windows,
            // and webc paths do not allow them either.
            if name.contains(['\\', ':']) || !is_plain_file_name(&name) {
                return Err(ConversionError::msg(format!(
                    "entry '{path}' in volume '{volume_name}' is not a plain file name"
                )));
            }
            if metadata.is_dir() {
                dirs.push(path);
            }
        }
    }
    Ok(())
}

/// Convert a webc image into a directory with a wasmer.toml file that can
/// be used for generating a new package.
pub fn webc_to_package_dir(webc: &Container, target_dir: &Path) -> Result<(), ConversionError> {
    let mut pkg_manifest = wasmer_config::package::Manifest::new_empty();

    let manifest = webc.manifest();
    // Convert the package annotation.

    let pkg_annotation = manifest
        .wapm()
        .map_err(|err| ConversionError::msg(format!("could not read package annotation: {err}")))?;
    if let Some(ann) = pkg_annotation {
        let mut pkg = wasmer_config::package::Package::new_empty();

        pkg.name = ann.name;
        pkg.version = if let Some(raw) = ann.version {
            let v = raw
                .parse()
                .map_err(|e| ConversionError::with_cause("invalid package version", e))?;
            Some(v)
        } else {
            None
        };

        pkg.description = ann.description;
        pkg.license = ann.license;

        // TODO: map license_file and README (paths!)

        pkg.homepage = ann.homepage;
        pkg.repository = ann.repository;
        pkg.private = ann.private;
        pkg.entrypoint = manifest.entrypoint.clone();

        pkg_manifest.package = Some(pkg);
    }

    // Map dependencies.
    for (_name, target) in &manifest.use_map {
        match target {
            webc::metadata::UrlOrManifest::Url(_url) => {
                // Not supported.
            }
            webc::metadata::UrlOrManifest::Manifest(_) => {
                // Not supported.
            }
            webc::metadata::UrlOrManifest::RegistryDependentUrl(raw) => {
                let (name, version) = if let Some((name, version_raw)) = raw.split_once('@') {
                    let version = version_raw.parse().map_err(|err| {
                        ConversionError::with_cause(
                            format!("Could not parse version of dependency: '{raw}'"),
                            err,
                        )
                    })?;
                    (name.to_string(), version)
                } else {
                    (raw.to_string(), "*".parse().unwrap())
                };

                pkg_manifest.dependencies.insert(name, version);
            }
        }
    }

    // Convert filesystem mappings.

    let mut volumes = Vec::new();
    let fs_annotation = manifest
        .filesystem()
        .map_err(|err| ConversionError::msg(format!("could not read fs annotation: {err}")))?;
    if let Some(ann) = fs_annotation {
        for mapping in ann.0 {
            if mapping.from.is_some() {
                // wasmer.toml does not allow specifying dependency mounts.
                continue;
            }

            let volume = webc.get_volume(&mapping.volume_name).ok_or_else(|| {
                ConversionError::msg(format!(
                    "Package annotations specify a volume that does not exist: '{}'",
                    mapping.volume_name
                ))
            })?;

            let mut segments = relative_segments("volume name", &mapping.volume_name)?;
            check_volume_entries(&volume, &mapping.volume_name)?;
            let volume_path = segments
                .iter()
                .fold(PathBuf::from(target_dir), |path, segment| {
                    path.join(segment)
                });
            if let Some(subpath) = &mapping.host_path {
                segments.extend(relative_segments("host path", subpath)?);
            }

            let source_path = format!("./{}", segments.join("/"));
            pkg_manifest
                .fs
                .insert(mapping.mount_path, source_path.into());
            volumes.push((volume, volume_path));
        }
    }

    // Convert modules.

    let module_dir_name = "modules";
    let module_dir = target_dir.join(module_dir_name);

    let mut atoms = Vec::new();
    for (atom_name, data) in webc.atoms() {
        let file_name = atom_file_name(&atom_name)?;
        atoms.push((module_dir.join(file_name), data));

        let relative_path = format!("./{module_dir_name}/{file_name}");

        pkg_manifest.modules.push(wasmer_config::package::Module {
            name: atom_name,
            source: relative_path.into(),
            abi: wasmer_config::package::Abi::None,
            kind: None,
            interfaces: None,
            bindings: None,
            annotations: None,
        });
    }

    // Convert commands.
    for (name, spec) in &manifest.commands {
        let mut annotations = toml::Table::new();
        for (key, value) in &spec.annotations {
            if key == webc::metadata::annotations::Atom::KEY {
                continue;
            }

            let raw_toml = toml::to_string(&value).unwrap();
            let toml_value = toml::from_str::<toml::Value>(&raw_toml).unwrap();
            annotations.insert(key.into(), toml_value);
        }

        let atom_annotation = spec
            .annotation::<webc::metadata::annotations::Atom>(webc::metadata::annotations::Atom::KEY)
            .map_err(|err| {
                ConversionError::msg(format!(
                    "could not read atom annotation for command '{name}': {err}"
                ))
            })?
            .ok_or_else(|| {
                ConversionError::msg(format!(
                    "Command '{name}' is missing the required atom annotation"
                ))
            })?;

        let module = if let Some(dep) = atom_annotation.dependency {
            ModuleReference::Dependency {
                dependency: dep,
                module: atom_annotation.name,
            }
        } else {
            ModuleReference::CurrentPackage {
                module: atom_annotation.name,
            }
        };

        let cmd = wasmer_config::package::Command::V2(wasmer_config::package::CommandV2 {
            name: name.clone(),
            module,
            runner: spec.runner.clone(),
            annotations: Some(wasmer_config::package::CommandAnnotations::Raw(
                annotations.into(),
            )),
        });

        pkg_manifest.commands.push(cmd);
    }

    let manifest_toml = toml::to_string(&pkg_manifest)
        .map_err(|err| ConversionError::with_cause("could not serialize package manifest", err))?;

    // Only write once every name from the container has been checked.
    for (volume, volume_path) in volumes {
        std::fs::create_dir_all(&volume_path).map_err(|err| {
            ConversionError::with_cause(
                format!(
                    "could not create volume directory '{}'",
                    volume_path.display()
                ),
                err,
            )
        })?;

        volume.unpack("/", &volume_path).map_err(|err| {
            ConversionError::with_cause("could not unpack volume to filesystem", err)
        })?;
    }

    if !atoms.is_empty() {
        std::fs::create_dir_all(&module_dir).map_err(|err| {
            ConversionError::with_cause(
                format!("Could not create directory '{}'", module_dir.display()),
                err,
            )
        })?;
        for (atom_path, data) in atoms {
            std::fs::write(&atom_path, &data).map_err(|err| {
                ConversionError::with_cause(
                    format!("Could not write atom to path '{}'", atom_path.display()),
                    err,
                )
            })?;
        }
    }

    std::fs::write(target_dir.join("wasmer.toml"), manifest_toml)
        .map_err(|err| ConversionError::with_cause("could not write wasmer.toml", err))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs::create_dir_all;

    use pretty_assertions::assert_eq;

    use crate::{package::Package, utils::from_bytes};

    use super::*;

    /// Build a webc v3 container whose filesystem annotation mounts each
    /// volume at `/mnt<i>` with the given `host_path`. Every volume holds a
    /// single file named `file`.
    fn container_with_names(
        volumes: &[&str],
        host_path: Option<&str>,
        atoms: &[&str],
    ) -> Container {
        container_with_entry(volumes, host_path, atoms, &["file"])
    }

    /// Like [`container_with_names`], but every volume holds a single file at
    /// `entry`, one directory per segment before the last.
    fn container_with_entry(
        volumes: &[&str],
        host_path: Option<&str>,
        atoms: &[&str],
        entry: &[&str],
    ) -> Container {
        use std::collections::BTreeMap;

        use webc::{
            PathSegment,
            metadata::{
                Manifest,
                annotations::{FileSystemMapping, FileSystemMappings},
            },
            v3::{
                ChecksumAlgorithm, SignatureAlgorithm, Timestamps,
                write::{DirEntry, Directory, FileEntry, Writer},
            },
        };

        let mappings = volumes
            .iter()
            .enumerate()
            .map(|(i, name)| FileSystemMapping {
                from: None,
                volume_name: name.to_string(),
                host_path: host_path.map(str::to_string),
                mount_path: format!("/mnt{i}"),
            })
            .collect();
        let mut manifest = Manifest::default();
        manifest.package.insert(
            FileSystemMappings::KEY.to_string(),
            ciborium::Value::serialized(&FileSystemMappings(mappings)).unwrap(),
        );

        let atoms: BTreeMap<PathSegment, FileEntry<'_>> = atoms
            .iter()
            .map(|name| {
                (
                    name.parse().unwrap(),
                    FileEntry::owned(b"ATOM".to_vec(), Timestamps::default()),
                )
            })
            .collect();

        let mut writer = Writer::new(ChecksumAlgorithm::Sha256)
            .write_manifest(&manifest)
            .unwrap()
            .write_atoms(atoms)
            .unwrap();
        for name in volumes {
            let (file_name, dirs) = entry.split_last().unwrap();
            let file = DirEntry::File(FileEntry::owned(b"VOLUME".to_vec(), Timestamps::default()));
            let mut root = Directory::new(
                BTreeMap::from([(file_name.parse().unwrap(), file)]),
                Timestamps::default(),
            );
            for dir in dirs.iter().rev() {
                root = Directory::new(
                    BTreeMap::from([(dir.parse().unwrap(), DirEntry::Dir(root))]),
                    Timestamps::default(),
                );
            }
            writer.write_volume(name, root).unwrap();
        }
        from_bytes(writer.finish(SignatureAlgorithm::None).unwrap()).unwrap()
    }

    /// See <https://github.com/wasmerio/wasmer/pull/6711>.
    #[test]
    fn webc_to_package_dir_rejects_volume_names_outside_target_dir() {
        for name in ["../outside", "/../outside", "nested/../../outside"] {
            let tmpdir = tempfile::tempdir().unwrap();
            let target_dir = tmpdir.path().join("out");
            create_dir_all(&target_dir).unwrap();

            let result =
                webc_to_package_dir(&container_with_names(&[name], None, &[]), &target_dir);

            assert!(result.is_err(), "volume name {name:?} was accepted");
            assert!(
                !tmpdir.path().join("outside").exists(),
                "volume name {name:?} was unpacked outside the target directory"
            );
        }
    }

    /// See <https://github.com/wasmerio/wasmer/pull/6711>.
    #[test]
    fn webc_to_package_dir_rejects_atom_names_outside_target_dir() {
        let tmpdir = tempfile::tempdir().unwrap();
        let absolute = tmpdir.path().join("absolute.wasm");
        let absolute = absolute.to_str().unwrap();

        for name in ["../../outside.wasm", absolute] {
            let target_dir = tmpdir.path().join("out");
            create_dir_all(&target_dir).unwrap();

            let result =
                webc_to_package_dir(&container_with_names(&[], None, &[name]), &target_dir);

            assert!(result.is_err(), "atom name {name:?} was accepted");
            assert!(
                !tmpdir.path().join("outside.wasm").exists(),
                "atom name {name:?} was written outside the target directory"
            );
            assert!(
                !tmpdir.path().join("absolute.wasm").exists(),
                "atom name {name:?} was written outside the target directory"
            );
        }
    }

    /// See <https://github.com/wasmerio/wasmer/pull/6711>.
    #[test]
    fn webc_to_package_dir_writes_nothing_when_a_name_is_rejected() {
        let tmpdir = tempfile::tempdir().unwrap();
        let target_dir = tmpdir.path().join("out");
        create_dir_all(&target_dir).unwrap();

        let webc = container_with_names(&["/public"], None, &["mywasm", "../../outside.wasm"]);
        let result = webc_to_package_dir(&webc, &target_dir);

        assert!(result.is_err(), "the escaping atom name was accepted");
        assert_eq!(
            std::fs::read_dir(&target_dir).unwrap().count(),
            0,
            "the target directory was written to before the names were checked"
        );
    }

    /// See <https://github.com/wasmerio/wasmer/pull/6711>.
    #[test]
    fn webc_to_package_dir_rejects_host_paths_outside_volume() {
        let tmpdir = tempfile::tempdir().unwrap();
        let target_dir = tmpdir.path().join("out");
        create_dir_all(&target_dir).unwrap();

        let webc = container_with_names(&["/public"], Some("../../outside"), &[]);
        let result = webc_to_package_dir(&webc, &target_dir);

        assert!(
            result.is_err(),
            "wasmer.toml was generated with an [fs] source outside the package: {:?}",
            std::fs::read_to_string(target_dir.join("wasmer.toml")),
        );
        assert_eq!(std::fs::read_dir(&target_dir).unwrap().count(), 0);
    }

    #[test]
    fn webc_to_package_dir_rejects_volume_entry_names() {
        let entries: &[&[&str]] = &[
            &["/abs"],
            &["d/../../x"],
            &["d", "../../x"],
            &["d", "/abs"],
            &["a\\b"],
            &["c:x"],
        ];
        for entry in entries {
            let tmpdir = tempfile::tempdir().unwrap();
            let target_dir = tmpdir.path().join("out");
            create_dir_all(&target_dir).unwrap();

            let webc = container_with_entry(&["/public"], None, &["mywasm"], entry);
            let result = webc_to_package_dir(&webc, &target_dir);

            assert!(result.is_err(), "volume entry {entry:?} was accepted");
            assert_eq!(
                std::fs::read_dir(&target_dir).unwrap().count(),
                0,
                "the target directory was written to before volume entry {entry:?} was checked"
            );
            assert!(!tmpdir.path().join("x").exists());
        }
    }

    #[test]
    fn webc_to_package_dir_unpacks_nested_volume_entries() {
        let tmpdir = tempfile::tempdir().unwrap();
        let target_dir = tmpdir.path().join("out");
        create_dir_all(&target_dir).unwrap();

        let webc = container_with_entry(&["/public"], None, &[], &["a", "b", "c.txt"]);
        webc_to_package_dir(&webc, &target_dir).unwrap();

        assert_eq!(
            std::fs::read_to_string(target_dir.join("public/a/b/c.txt")).unwrap(),
            "VOLUME",
        );
    }

    #[test]
    fn webc_to_package_dir_unpacks_nested_and_root_volumes() {
        let tmpdir = tempfile::tempdir().unwrap();
        let target_dir = tmpdir.path().join("out");
        create_dir_all(&target_dir).unwrap();

        let webc = container_with_names(&["/nested/dir", "/"], None, &[]);
        webc_to_package_dir(&webc, &target_dir).unwrap();

        assert_eq!(
            std::fs::read_to_string(target_dir.join("nested/dir/file")).unwrap(),
            "VOLUME",
        );
        assert_eq!(
            std::fs::read_to_string(target_dir.join("file")).unwrap(),
            "VOLUME",
        );
        let manifest = std::fs::read_to_string(target_dir.join("wasmer.toml")).unwrap();
        assert!(
            manifest.contains(r#""/mnt0" = "./nested/dir""#),
            "unexpected wasmer.toml:\n{manifest}"
        );
        assert!(
            manifest.contains(r#""/mnt1" = "./""#),
            "unexpected wasmer.toml:\n{manifest}"
        );
    }

    // Build a webc from a package directory, and then restore the directory
    // from the webc.
    #[test]
    fn test_wasmer_package_webc_roundtrip() {
        let tmpdir = tempfile::tempdir().unwrap();
        let dir = tmpdir.path();

        let webc = {
            let dir_input = dir.join("input");
            let dir_public = dir_input.join("public");

            create_dir_all(&dir_public).unwrap();

            std::fs::write(dir_public.join("index.html"), "INDEX").unwrap();

            std::fs::write(dir_input.join("mywasm.wasm"), "()").unwrap();

            std::fs::write(
                dir_input.join("wasmer.toml"),
                r#"
[package]
name = "testns/testpkg"
version = "0.0.1"
description = "descr1"
license = "MIT"

[dependencies]
"wasmer/python" = "8.12.0"

[fs]
public = "./public"

[[module]]
name = "mywasm"
source = "./mywasm.wasm"

[[command]]
name = "run"
module = "mywasm"
runner = "wasi"

[command.annotations.wasi]
env =  ["A=B"]
main-args = ["/mounted/script.py"]
"#,
            )
            .unwrap();

            let pkg = Package::from_manifest(dir_input.join("wasmer.toml")).unwrap();
            let raw = pkg.serialize().unwrap();
            from_bytes(raw).unwrap()
        };

        let dir_output = dir.join("output");
        webc_to_package_dir(&webc, &dir_output).unwrap();

        assert_eq!(
            std::fs::read_to_string(dir_output.join("public/index.html")).unwrap(),
            "INDEX",
        );

        assert_eq!(
            std::fs::read_to_string(dir_output.join("modules/mywasm")).unwrap(),
            "()",
        );

        assert_eq!(
            std::fs::read_to_string(dir_output.join("wasmer.toml"))
                .unwrap()
                .trim(),
            r#"

[package]
license = "MIT"
entrypoint = "run"

[dependencies]
"wasmer/python" = "^8.12.0"

[fs]
"/public" = "./public"

[[module]]
name = "mywasm"
source = "./modules/mywasm"

[[command]]
name = "run"
module = "mywasm"
runner = "https://webc.org/runner/wasi"

[command.annotations.wasi]
atom = "mywasm"
env = ["A=B"]
main-args = ["/mounted/script.py"]
            "#
            .trim(),
        );
    }
}
