//! What `wasmer run`'s progress line shows while the SDK loads packages and modules.

use wasmer_sdk::{
    ModuleObserver, ModulePhase, PackageLoadOptions, PackageLoadPhase, PackageLoadProgress,
    PackageProgress,
};

use crate::utils::progress::Progress;

/// Shows the lookup and the downloads of the package `name` on `progress`.
pub(super) fn package_progress(progress: &Progress, name: &str) -> PackageLoadOptions {
    let (progress, name) = (progress.clone(), name.to_owned());
    PackageLoadOptions::default().on_progress(move |load| {
        progress.set_message(package_message(&name, &load));
        if let Some(package) = downloading(&load) {
            let download = &package.download;
            progress.set_bytes(download.downloaded_bytes, download.total_bytes);
        }
    })
}

fn package_message(name: &str, load: &PackageLoadProgress) -> String {
    match (load.phase, downloading(load)) {
        (PackageLoadPhase::Resolving, _) => format!("Looking up {name}"),
        (PackageLoadPhase::Downloading, Some(package)) => format!("Downloading {}", package.id),
        _ => format!("Loading {name}"),
    }
}

fn downloading(load: &PackageLoadProgress) -> Option<&PackageProgress> {
    load.packages
        .iter()
        .find(|package| package.phase == PackageLoadPhase::Downloading)
}

/// Shows each module the guest loads on `progress`, `execve` targets included, and clears
/// it before the module runs.
pub(super) fn module_progress(progress: &Progress) -> ModuleObserver {
    let progress = progress.clone();
    ModuleObserver::new(move |module| match module.phase {
        ModulePhase::Loading => progress.set_message(module_message(&module.module)),
        ModulePhase::Compiling { step, steps } => {
            progress.set_message(module_message(&module.module));
            progress.set_steps(step, steps);
        }
        ModulePhase::Finished => progress.clear(),
        _ => {}
    })
}

fn module_message(module: &str) -> String {
    format!("Compiling module {}", module.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::{module_message, package_message};
    use wasmer_sdk::{DownloadProgress, PackageLoadPhase, PackageLoadProgress, PackageProgress};

    #[test]
    fn package_messages_name_the_lookup_and_the_download() {
        let download = DownloadProgress {
            downloaded_bytes: 0,
            total_bytes: None,
            percent: None,
        };
        let message = |phase| {
            let progress = PackageLoadProgress {
                phase,
                download: download.clone(),
                packages: vec![PackageProgress {
                    id: "ns/dependency@1.0.0".to_owned(),
                    phase,
                    cached: false,
                    download: download.clone(),
                }],
            };
            package_message("ns/package", &progress)
        };
        assert_eq!(
            message(PackageLoadPhase::Resolving),
            "Looking up ns/package"
        );
        assert_eq!(
            message(PackageLoadPhase::Downloading),
            "Downloading ns/dependency@1.0.0"
        );
        assert_eq!(message(PackageLoadPhase::Loading), "Loading ns/package");
    }

    #[test]
    fn module_messages_name_the_module_in_lowercase() {
        assert_eq!(module_message("22D43FB1"), "Compiling module 22d43fb1");
    }
}
