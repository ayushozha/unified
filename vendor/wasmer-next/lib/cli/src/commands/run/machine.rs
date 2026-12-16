//! Runs programs on the WASIX v2 kernel through the Wasmer SDK (`lib/sdk/native`): WASIX v2
//! modules, WASIX v1 and WASI preview1 modules through the kernel's v1 compatibility ABI,
//! packages whose command runs one of them, `#!` scripts and precompiled modules. See
//! `docs/architecture/sdk-and-cli.md` for how each `wasmer run` option maps onto the SDK.

use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::Ordering},
};

use anyhow::{Context, Error, bail};
use wasmer::{Engine, Module};
use wasmer_config::filesystem::MAPPED_CURRENT_DIR_DEFAULT_PATH;
use wasmer_config::network_rules::{
    Direction as RuleDirection, DomainSpec, IPV4Spec, IPV6Spec, PortSpec, Rule, Ruleset,
};
use wasmer_sdk as sdk;
use wasmer_sdk::wasix::{Dns, Uname, Wasix};
use wasmer_types::target::Target;

use super::{
    GuestExit, Run, exit_with_wasi_exit_code,
    extensions::NAPI_NAMESPACE,
    progress::{module_progress, package_progress},
    wasi::{AutoPublishMode, DnsMode, UsedPackage, utf8_env_part},
};
#[cfg(unix)]
use super::{terminal::HostTerminal, terminal_signals::TerminalSignals};
use crate::backend::{BackendType, RuntimeOptions};
use crate::utils::{PublishedProtocol, progress::Progress};

/// The inbound rules of `--net=<RULES>`, which the kernel asks about the addresses programs
/// bind and accept from. Its outbound rules are patterns of the policy
/// ([`outbound_patterns`]), so outbound this says yes.
#[derive(Debug)]
struct InboundRules(Ruleset);

impl sdk::NetworkRules for InboundRules {
    fn allows_socket(&self, addr: SocketAddr, direction: sdk::Direction) -> bool {
        match direction {
            sdk::Direction::Inbound => self.0.allows_socket(addr, RuleDirection::Inbound),
            sdk::Direction::Outbound => true,
        }
    }

    fn allows_domain(&self, _domain: &str) -> bool {
        true
    }

    fn resolved_domain(&self, _domain: &str, _addrs: &[std::net::IpAddr]) {}
}

/// The outbound rules of `--net=<RULES>` as `--net-allow` and `--net-deny` patterns: the
/// `allow` list, then the `deny` list. A `dns:deny` rule refuses the name whatever its
/// ports, as it refused the DNS question. `*example.com` once also matched
/// `badexample.com`; it is `example.com` and the names under it.
fn outbound_patterns(rules: &Ruleset) -> (Vec<String>, Vec<String>) {
    let ports = |spec: &PortSpec| match spec {
        PortSpec::All => String::new(),
        PortSpec::Port(port) => format!(":{port}"),
        PortSpec::PortRange(range) => format!(":{}-{}", range.start(), range.end()),
    };
    let outbound = |direction| direction != RuleDirection::Inbound;
    let (mut allow, mut deny) = (Vec::new(), Vec::new());
    for rule in rules.rules() {
        let (rule, denied) = match &rule {
            Rule::Neg(rule) => (rule.as_ref(), true),
            rule => (rule, false),
        };
        let list = if denied { &mut deny } else { &mut allow };
        match rule {
            Rule::DNS(dns) => {
                let ports = if denied {
                    String::new()
                } else {
                    ports(&dns.allowed_ports())
                };
                let names = match dns.domain() {
                    DomainSpec::All => vec!["*".to_owned()],
                    DomainSpec::Domain(name) => vec![name.clone()],
                    DomainSpec::DomainGlob(tail) => match tail.strip_prefix('.') {
                        Some(parent) => vec![format!("*.{parent}")],
                        None => vec![tail.clone(), format!("*.{tail}")],
                    },
                };
                list.extend(names.into_iter().map(|name| format!("{name}{ports}")));
            }
            Rule::IPV4(rule) if outbound(rule.direction()) => {
                let ports = ports(rule.port_spec());
                match rule.ip_spec() {
                    IPV4Spec::All => list.push(format!("0.0.0.0/0{ports}")),
                    IPV4Spec::IP(ip) => list.push(format!("{ip}{ports}")),
                    IPV4Spec::IPRange(range) => {
                        list.extend(range.iter().map(|net| format!("{net}{ports}")));
                    }
                }
            }
            Rule::IPV6(rule) if outbound(rule.direction()) => {
                let ports = ports(rule.port_spec());
                match rule.ip_spec() {
                    IPV6Spec::All => list.push(format!("[::/0]{ports}")),
                    IPV6Spec::IP(ip) => list.push(format!("[{ip}]{ports}")),
                    IPV6Spec::IPRange(range) => {
                        list.extend(range.iter().map(|net| format!("[{net}]{ports}")));
                    }
                }
            }
            _ => {}
        }
    }
    (allow, deny)
}

/// What `wasmer run` starts.
pub(super) enum Program {
    /// A package's command: `--entrypoint`, or the package's entrypoint. `registry` is the
    /// specifier of a package from the registry, for its errors.
    Package {
        source: sdk::PackageSource,
        registry: Option<String>,
    },
    /// A module file on the host, which runs as its path.
    Module { path: PathBuf, wasm: Vec<u8> },
    /// A precompiled module (`wasmer compile` output), which runs as compiled.
    Compiled {
        path: PathBuf,
        engine: Engine,
        module: Module,
    },
    /// The `#!` script at the guest path `guest`, which `execve` hands to its interpreter,
    /// and the host directory to map to [`SCRIPT_DIR`] for it, if any.
    Script {
        guest: String,
        script_dir: Option<PathBuf>,
    },
}

impl Program {
    fn is_package(&self) -> bool {
        matches!(self, Self::Package { .. })
    }

    /// Whether the module the run was given imports from a module whose name starts with
    /// `namespace`. A package tells of its own modules ([`sdk::Package::imports_from`]).
    fn imports_from(&self, namespace: &str) -> bool {
        match self {
            Self::Module { wasm, .. } => sdk::module_imports_from(wasm, namespace),
            Self::Compiled { module, .. } => imports_from(module, namespace),
            Self::Package { .. } | Self::Script { .. } => false,
        }
    }
}

/// Whether `module` imports from a module whose name starts with `namespace`.
pub(super) fn imports_from(module: &Module, namespace: &str) -> bool {
    module
        .imports()
        .any(|import| import.module().starts_with(namespace))
}

/// Where `wasmer run` maps the directory of a host script outside every `--volume`, so its
/// interpreter can read it.
const SCRIPT_DIR: &str = "/run/wasmer/script";

/// Whether the host file at `path` is a `#!` script, which runs as its interpreter on the
/// machine.
pub(super) fn is_script(path: &Path) -> bool {
    let mut magic = [0; 2];
    std::fs::File::open(path)
        .and_then(|mut file| io::Read::read_exact(&mut file, &mut magic))
        .is_ok_and(|()| magic == *b"#!")
}

/// The engines `wasmer run` compiles with, for the SDK: for each image the machine compiles,
/// the engine of the backend [`RuntimeOptions::get_backend_for_features`] picks for its
/// features (with the `--enable-*` flags), starting with the one `wasmer run` picked. One
/// engine per backend, so an `execve`d image that needs another backend gets one.
fn engine_factory(options: RuntimeOptions, first: (BackendType, Engine)) -> sdk::EngineFactory {
    let engines = Mutex::new(vec![first]);
    sdk::EngineFactory::new(move |features| {
        let features = options.with_configured_features(features.clone());
        let target = Target::default();
        let backend = options.get_backend_for_features(&features, &target)?;
        let mut engines = engines.lock().unwrap();
        if let Some((_, engine)) = engines.iter().find(|(existing, _)| *existing == backend) {
            return Ok(engine.clone());
        }
        let engine = backend.get_engine(&target, &options)?;
        engines.push((backend, engine.clone()));
        Ok(engine)
    })
}

/// Recognize function namespaces in the historical version order; HTTP is an extension.
fn validate_wasi_versions(module: &Module) -> Result<(), Error> {
    let versions: Vec<_> = [
        "wasi_unstable",
        "wasi_snapshot_preview1",
        "wasix_32v1",
        "wasix_64v1",
    ]
    .into_iter()
    .filter(|namespace| {
        module
            .imports()
            .functions()
            .any(|import| import.module() == *namespace)
    })
    .collect();
    if versions.len() >= 2 {
        let names = versions
            .iter()
            .map(|version| format!("`{version}`"))
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "Found more than 1 WASI version in this module ({names}) and `--deny-multiple-wasi-versions` is enabled."
        );
    }
    Ok(())
}

/// The checks every module of a run has to pass.
fn validate_module(
    module: &Module,
    deny_multiple_wasi_versions: bool,
    extensions: &[ExperimentalExtension],
) -> Result<(), Error> {
    if deny_multiple_wasi_versions {
        validate_wasi_versions(module)?;
    }
    extensions
        .iter()
        .try_for_each(|extension| extension.validate(module))
}

/// An extension that `wasmer run` gives its guests only when asked to.
struct ExperimentalExtension {
    /// What the names of its import modules start with, before their version.
    namespace: &'static str,
    name: &'static str,
    option: &'static str,
    enabled: bool,
    /// Whether this build has it.
    included: bool,
}

impl ExperimentalExtension {
    fn validate(&self, module: &Module) -> Result<(), Error> {
        if !imports_from(module, self.namespace) {
            return Ok(());
        }
        if !self.included {
            bail!(
                "This module imports {}, which this build of Wasmer does not include.",
                self.name
            );
        }
        if !self.enabled {
            bail!(
                "This module imports {}. Re-run with `{}` to enable its experimental support.",
                self.name,
                self.option
            );
        }
        Ok(())
    }
}

/// Host files explicitly selected by `--map-command`, above package commands. Like v1's
/// builder map, a repeated alias selects the last host file before any file is read.
fn mapped_commands(mappings: &[String]) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut paths = HashMap::new();
    for mapping in mappings {
        let (name, path) = mapping.split_once('=').with_context(|| {
            format!("Invalid --map-command flag: expected <ALIAS>=<HOST_PATH>, got '{mapping}'")
        })?;
        let (name, path) = (name.trim(), path.trim());
        if matches!(name, "" | "." | "..") || name.contains(['/', '\0']) {
            bail!("Invalid --map-command alias: '{name}' must be a file name");
        }
        if path.is_empty() {
            bail!("Invalid --map-command flag - host path cannot be empty: '{mapping}'");
        }
        paths.insert(name.to_string(), PathBuf::from(path));
    }
    paths
        .into_iter()
        .map(|(name, path)| {
            let bytes = std::fs::read(&path)
                .with_context(|| format!("cannot read --map-command file {}", path.display()))?;
            Ok((name, bytes))
        })
        .collect()
}

/// Whether the machine runs `module`, a precompiled module: one importing WASIX v2, or WASIX v1
/// or WASI preview1. A module with neither is plain WebAssembly; a v1 flavour the kernel
/// cannot serve is an error.
pub(super) fn runs_on_machine(module: &Module) -> Result<bool, Error> {
    Wasix::runs_module(module).map_err(unsupported_module)
}

/// [`runs_on_machine`] for `wasm`, a module not compiled yet, from its imports alone.
pub(super) fn wasm_runs_on_machine(wasm: &[u8]) -> Result<bool, Error> {
    Wasix::runs_wasm(wasm).map_err(unsupported_module)
}

/// `error`, from the SDK, as `wasmer run` reports it: why the machine cannot serve the module.
fn unsupported_module(error: sdk::Error) -> Error {
    match error {
        sdk::Error::InvalidArgument { message } => Error::msg(message),
        error => error.into(),
    }
}

/// `error`, from the SDK, as `wasmer run` reports it: a failed registry query as "Unable to
/// find … in the registry", with the query's error below it.
fn load_error(error: sdk::Error, registry: Option<&str>) -> Error {
    match (error, registry) {
        (sdk::Error::PackageQuery { message, .. }, Some(specifier)) => {
            Error::msg(message).context(format!("Unable to find \"{specifier}\" in the registry"))
        }
        (sdk::Error::PackageQuery { message, .. } | sdk::Error::PackageLoad { message, .. }, _) => {
            Error::msg(message)
        }
        (error, _) => error.into(),
    }
}

impl Run {
    /// Runs `program` on the SDK, its images compiling with `engine` (the backend `wasmer
    /// run` picked) or another backend they need, driven on the tokio runtime `handle`, and
    /// exits with its status.
    pub(super) fn execute_program(
        &self,
        program: Program,
        engine: (BackendType, Engine),
        handle: &tokio::runtime::Handle,
        pb: &Progress,
    ) -> Result<(), Error> {
        self.reject_options_unsupported_by_the_machine(program.is_package())?;
        #[cfg(unix)]
        raise_open_file_limit();

        let client = self.client(engine, pb)?;
        let result = handle.block_on(self.run_program(&client, program, handle, pb));
        // Exit before the runtimes are dropped: a guest blocked reading stdin leaves an
        // uncancellable read on a thread of its own, and waiting for it would hang.
        exit_with_wasi_exit_code(result)
    }

    /// The SDK client: the registry, local packages and caches `wasmer run` uses, its
    /// compiler backends, `--deny-multiple-wasi-versions`, and the modules' progress on
    /// `pb`.
    fn client(&self, engine: (BackendType, Engine), pb: &Progress) -> Result<sdk::Wasmer, Error> {
        let env = &self.env;
        let endpoint = self.wasi.graphql_endpoint(env)?;
        let token = env
            .config()?
            .registry
            .get_login_token_for_registry(endpoint.as_str());
        let config = sdk::WasmerConfig {
            cache: sdk::CacheConfig {
                root: env.cache_dir().to_path_buf(),
                compiled_modules: self.wasi.uses_module_cache(&self.rt),
            },
            registry: sdk::RegistryConfig {
                endpoint: Some(endpoint.to_string()),
                token,
                download_tokens: super::wasi::tokens_by_authority(env)?.into_iter().collect(),
                local_packages: self.wasi.local_packages(),
                offline: self.wasi.offline,
            },
            engine: Some(engine_factory(self.rt.clone(), engine)),
            validate_module: Some(self.module_validator()),
            module_progress: Some(module_progress(pb)),
            ..sdk::WasmerConfig::default()
        };
        sdk::Wasmer::with_config(config).map_err(Error::from)
    }

    pub(super) fn module_validator(&self) -> sdk::ModuleValidator {
        let deny_multiple_wasi_versions = self.wasi.deny_multiple_wasi_versions;
        let extensions = [
            ExperimentalExtension {
                namespace: "wasmer_gui_v",
                name: "the GUI",
                option: "--experimental-gui",
                enabled: self.experimental_gui,
                included: cfg!(feature = "gui"),
            },
            ExperimentalExtension {
                namespace: "wasmer_webgpu_v",
                name: "WebGPU",
                option: "--experimental-webgpu",
                enabled: self.experimental_webgpu,
                included: cfg!(feature = "webgpu"),
            },
            ExperimentalExtension {
                namespace: "wasmer_media_v",
                name: "audio and video",
                option: "--experimental-media",
                enabled: self.experimental_media,
                included: cfg!(feature = "media"),
            },
        ];
        let napi = self.napi.clone();
        sdk::ModuleValidator::new(move |module| {
            validate_module(module, deny_multiple_wasi_versions, &extensions)?;
            // Decided after this validator is made: see `Run::give_napi`.
            let napi = ExperimentalExtension {
                namespace: NAPI_NAMESPACE,
                name: "N-API",
                option: "--experimental-napi",
                enabled: napi.load(Ordering::Relaxed),
                included: cfg!(feature = "napi-v8"),
            };
            napi.validate(module)
        })
    }

    async fn run_program(
        &self,
        client: &sdk::Wasmer,
        program: Program,
        handle: &tokio::runtime::Handle,
        pb: &Progress,
    ) -> Result<(), Error> {
        pb.set_message("Loading packages");
        let main = match &program {
            Program::Package { source, registry } => Some(
                client
                    .packages()
                    .load_with_options(
                        source.clone(),
                        package_progress(pb, registry.as_deref().unwrap_or("the package")),
                    )
                    .await
                    .map_err(|error| load_error(error, registry.as_deref()))?,
            ),
            Program::Module { .. } | Program::Compiled { .. } | Program::Script { .. } => None,
        };
        // `--use`: packages whose commands and volumes join the program's, under its own.
        let mut used = Vec::with_capacity(self.wasi.uses.len());
        for package in &self.wasi.uses {
            let Some(source) = package.source() else {
                continue;
            };
            let name = package.to_string();
            let registry = matches!(package, UsedPackage::Registry(_)).then_some(name.as_str());
            let package = client
                .packages()
                .load_with_options(source, package_progress(pb, &name))
                .await
                .map_err(|error| load_error(error, registry))
                .with_context(|| format!("Unable to load \"{name}\""))?;
            used.push(package);
        }
        // The program the run starts, and the ones a guest can start from its packages.
        self.give_napi(
            program.imports_from(NAPI_NAMESPACE)
                || main
                    .iter()
                    .chain(&used)
                    .any(|package| package.imports_from(NAPI_NAMESPACE)),
        );
        let (have_current_dir, host_dirs) = self.wasi.build_mapped_directories()?;
        let sandbox = self
            .sandbox(client, main.iter().chain(&used), &host_dirs, &program)?
            .await?;
        pb.clear();

        let (mut command, command_path) = match program {
            Program::Package { .. } => {
                let package = main.as_ref().expect("a package program loads its package");
                let name = match self.entrypoint.as_deref() {
                    Some(name) => name.to_owned(),
                    None => package.entrypoint().with_context(|| {
                        let mut commands = package.commands();
                        commands.sort();
                        format!(
                            "Unable to determine the package's entrypoint. Please choose one of {commands:?}"
                        )
                    })?,
                };
                let command = package
                    .command(name.clone())
                    .map_err(Error::from)
                    .with_context(|| {
                        format!("Unable to get metadata for the \"{name}\" command")
                    })?;
                (sandbox.command(command), Some(format!("/bin/{name}")))
            }
            // As its path, and installed nowhere: the guest's `/bin` does not list it.
            Program::Module { path, wasm } => {
                (sandbox.command_wasm(path.display().to_string(), wasm), None)
            }
            Program::Compiled {
                path,
                engine,
                module,
            } => (
                sandbox.command_module(path.display().to_string(), engine, module),
                None,
            ),
            Program::Script { guest, .. } => (sandbox.command(guest), None),
        };
        command
            .args(self.args.iter().cloned())
            .stdin(sdk::Stdio::Inherit)
            .stdout(sdk::Stdio::Inherit)
            .stderr(sdk::Stdio::Inherit)
            // A terminal on standard input becomes the guest's console, unless `--no-tty`.
            .host_console(!self.wasi.no_tty);
        for (key, value) in self.command_env()? {
            command.env(key, value);
        }
        // v1's precedence: the command's `cwd` annotation, then `--cwd`, then the mapped
        // current directory.
        if let Some(cwd) = &self.wasi.cwd {
            if !cwd.starts_with("/") {
                bail!("The working directory must be an absolute path");
            }
            command.default_dir(cwd);
        } else if have_current_dir {
            command.default_dir(MAPPED_CURRENT_DIR_DEFAULT_PATH);
        }

        #[cfg(unix)]
        let terminal = (!self.wasi.no_tty).then(HostTerminal::detect).flatten();
        // Listening before the guest starts, so no signal takes the host's default action.
        #[cfg(unix)]
        let signals = listen_for_signals(handle, terminal.clone())
            .context("cannot install signal handlers")?;
        #[cfg(not(unix))]
        let signals = listen_for_signals(handle).context("cannot install signal handlers")?;
        let mut process = command
            .spawn()
            .await
            .map_err(|error| explain_hidden_command(error, command_path.as_deref(), &host_dirs))?;
        let forwarders = signals.forward_to(handle, process.handle());
        // Restored when the run ends, before `wasmer` reports anything or exits.
        #[cfg(unix)]
        let raw = match terminal.as_ref().map(|terminal| terminal.raw()).transpose() {
            Ok(raw) => raw,
            Err(err) => {
                forwarders.shutdown().await;
                process.kill()?;
                return Err(Error::new(err).context("cannot put the terminal in raw mode"));
            }
        };
        let output = process.wait().await;
        forwarders.shutdown().await;
        #[cfg(unix)]
        drop(raw);
        // The process's `execve` of its file fails after it started, so a hidden command
        // shows up here.
        let output = output
            .map_err(|error| explain_hidden_command(error, command_path.as_deref(), &host_dirs))?;
        match output.status.code() {
            0 => Ok(()),
            status => Err(GuestExit(status).into()),
        }
    }

    /// The sandbox `program` runs in: `packages` (the program's first), the volumes
    /// (`host_dirs`), and the machine's options.
    fn sandbox<'a>(
        &self,
        client: &sdk::Wasmer,
        packages: impl Iterator<Item = &'a sdk::Package>,
        host_dirs: &[wasmer_config::filesystem::MappedDirectory],
        program: &Program,
    ) -> Result<sdk::SandboxBuilder, Error> {
        let wasi = &self.wasi;
        // Programs always reach the host's network for outgoing connections, through
        // `--net-allow` and `--net-deny` when given; their listeners show up on the host
        // through `--auto-publish` and `--publish`. The outbound rules of `--net=<RULES>`
        // join the lists, and with them nothing they leave out is reached; its inbound
        // rules are the kernel's (`InboundRules`).
        let rules = match &wasi.networking {
            Some(Some(rules)) => Some(rules.parse::<Ruleset>().context("invalid --net ruleset")?),
            _ => None,
        };
        let (mut allow, mut deny) = (wasi.net_allow.clone(), wasi.net_deny.clone());
        if let Some(rules) = &rules {
            let (allowed, denied) = outbound_patterns(rules);
            allow.extend(allowed);
            deny.extend(denied);
        }
        let mut network = sdk::net::Network::host();
        if !allow.is_empty() || !deny.is_empty() || rules.is_some() {
            let mut policy = sdk::net::Policy::new().deny(deny);
            if !allow.is_empty() || rules.is_some() {
                policy = policy.allow(allow);
            }
            policy
                .check()
                .context("invalid --net, --net-allow or --net-deny pattern")?;
            network = network.policy(policy);
        }
        // The routes go around the policy, which does not see where they send requests.
        for route in &wasi.net_route {
            let (host, url) = route
                .split_once('=')
                .with_context(|| format!("invalid --net-route `{route}`: it is `HOST=URL`"))?;
            network = network.route(host, url);
        }
        if !wasi.net_route.is_empty() && !matches!(wasi.dns, DnsMode::Builtin) {
            anyhow::bail!(
                "--net-route answers for a name through the machine's own DNS server, \
                 so it needs --dns=builtin"
            );
        }
        let mut sandbox = client
            .sandboxes()
            .create()
            .workspace(false)
            .network(network)
            .auto_publish(match wasi.auto_publish {
                AutoPublishMode::Same => sdk::AutoPublish::SameAddress,
                AutoPublishMode::Loopback => sdk::AutoPublish::Loopback,
                AutoPublishMode::Off => sdk::AutoPublish::Off,
            });
        for package in packages {
            sandbox = sandbox.package(package.clone());
        }
        if let Some(rules) = rules {
            sandbox = sandbox.network_rules(std::sync::Arc::new(InboundRules(rules)));
        }
        for port in &wasi.publish {
            let protocol = match port.protocol {
                PublishedProtocol::Tcp => sdk::PortProtocol::Tcp,
                PublishedProtocol::Udp => sdk::PortProtocol::Udp,
            };
            sandbox = sandbox.publish(port.host, port.guest_port, protocol);
        }
        for (name, wasm) in mapped_commands(&wasi.map_commands)? {
            sandbox = sandbox.override_command(name, wasm);
        }
        // `--volume`s go on top of the packages' volumes; one at `/` joins the root's
        // layers. A relative guest path is relative to `/`, where the machine starts.
        for dir in host_dirs {
            sandbox = sandbox.mount_host_dir(
                absolute_guest_path(&dir.guest),
                &dir.host,
                sdk::MountMode::ReadWrite,
            );
        }
        if let Program::Script {
            script_dir: Some(dir),
            ..
        } = program
        {
            sandbox = sandbox.mount_host_dir(SCRIPT_DIR, dir, sdk::MountMode::ReadOnly);
        }
        // The run's extensions: WASIX, which runs the program, then the others.
        sandbox = sandbox.extension(self.wasix()?);
        Ok(self.extend(sandbox))
    }

    /// WASIX as the run's options configure it: `--no-init`, `--http-client`, `--dns`,
    /// `--user`, and what `uname` reports.
    fn wasix(&self) -> Result<Wasix, Error> {
        let wasi = &self.wasi;
        let mut wasix = Wasix::new()
            .init(!wasi.no_init)
            .http_client(wasi.http_client)
            .dns(match wasi.dns {
                DnsMode::Builtin => Dns::Builtin,
                DnsMode::Host => Dns::Host,
                DnsMode::None => Dns::None,
            })
            .uname(self.uname()?);
        if let Some(user) = wasi.user {
            wasix = wasix.user(user.uid, user.gid);
        }
        Ok(wasix)
    }

    /// What `uname` reports, from `--hostname`, `--domainname` and the `--uname-*` options.
    fn uname(&self) -> Result<Uname, Error> {
        let wasi = &self.wasi;
        let fields = [
            (
                &wasi.hostname,
                "--hostname",
                Uname::with_nodename as fn(_, String) -> _,
            ),
            (&wasi.domainname, "--domainname", Uname::with_domainname),
            (&wasi.uname_release, "--uname-release", Uname::with_release),
            (&wasi.uname_version, "--uname-version", Uname::with_version),
            (&wasi.uname_machine, "--uname-machine", Uname::with_machine),
        ];
        let mut uname = Uname::default();
        for (value, option, set) in fields {
            if let Some(value) = value {
                uname = set(uname, value.clone()).with_context(|| format!("invalid {option}"))?;
            }
        }
        Ok(uname)
    }

    /// v1's sources in v1's precedence: forwarded host variables, the env file, then
    /// `--env`; a later value for a name replaces an earlier one. The command's `env`
    /// annotation and the machine's `HOME` and `PATH` apply below them.
    fn command_env(&self) -> Result<Vec<(String, String)>, Error> {
        let mut env: Vec<(String, String)> = Vec::new();
        let mut set = |key: String, value: String| {
            env.retain(|(k, _)| *k != key);
            env.push((key, value));
        };
        if self.wasi.forward_host_env {
            // The kernel's environment is UTF-8, so a variable that is not stays behind.
            for (key, value) in std::env::vars_os() {
                match (utf8_env_part(key), utf8_env_part(value)) {
                    (Ok(key), Ok(value)) => set(key, value),
                    (Err(err), _) | (_, Err(err)) => {
                        tracing::warn!(%err, "not forwarding a host environment variable");
                    }
                }
            }
        }
        for (key, value) in self.wasi.resolved_env_vars()? {
            set(key, value);
        }
        Ok(env)
    }

    /// The guest path of the host script at `path`: where the `--volume` mapping holding it
    /// (the innermost one, for nested mappings) shows it, or else in [`SCRIPT_DIR`], with its
    /// directory, which is returned too, to map there.
    pub(super) fn script_guest_path(
        &self,
        path: &Path,
    ) -> Result<(String, Option<PathBuf>), Error> {
        let script = path
            .canonicalize()
            .with_context(|| format!("Unable to find \"{}\"", path.display()))?;
        let (_, mapped) = self.wasi.build_mapped_directories()?;
        let in_volume = mapped
            .iter()
            .filter_map(|dir| Some((dir, script.strip_prefix(&dir.host).ok()?)))
            .max_by_key(|(dir, _)| dir.host.components().count());
        let (guest_dir, rest, script_dir) = match in_volume {
            Some((dir, rest)) => (dir.guest.as_str(), rest, None),
            None => {
                let dir = script
                    .parent()
                    .context("a script is a file in a directory")?;
                let name = script.strip_prefix(dir)?;
                (SCRIPT_DIR, name, Some(dir.to_path_buf()))
            }
        };
        let rest = rest
            .to_str()
            .with_context(|| format!("the path {} is not UTF-8", rest.display()))?;
        let mut guest = guest_dir.trim_end_matches('/').to_string();
        for part in rest.split(std::path::MAIN_SEPARATOR) {
            guest.push('/');
            guest.push_str(part);
        }
        Ok((guest, script_dir))
    }

    fn reject_options_unsupported_by_the_machine(&self, is_package: bool) -> Result<(), Error> {
        let wasi = &self.wasi;
        let given = [
            (
                "--enable-async-threads",
                wasi.enable_async_threads.is_some(),
            ),
            ("--enable-cpu-backoff", wasi.enable_cpu_backoff.is_some()),
            // For a package it picks the command.
            ("--entrypoint", !is_package && self.entrypoint.is_some()),
            // Every program starts at `_start`.
            (
                "--invoke",
                self.invoke.as_deref().is_some_and(|f| f != "_start"),
            ),
            // A trap kills the process with its signal; the kernel writes no core.
            ("--coredump-on-trap", self.coredump_on_trap.is_some()),
        ];

        let unsupported: Vec<_> = given
            .into_iter()
            .filter_map(|(name, is_given)| is_given.then_some(name))
            .collect();
        if !unsupported.is_empty() {
            bail!(
                "the WASIX v2 kernel does not support {} yet",
                unsupported.join(", ")
            );
        }
        Ok(())
    }
}

/// `guest`, a `--volume`'s guest path, as an absolute path: a relative one is relative to `/`.
fn absolute_guest_path(guest: &str) -> String {
    if guest.starts_with('/') {
        return guest.to_owned();
    }
    let mut absolute = String::new();
    for part in Path::new(guest).components() {
        if let std::path::Component::Normal(part) = part {
            absolute.push('/');
            absolute.push_str(&part.to_string_lossy());
        }
    }
    if absolute.is_empty() {
        absolute.push('/');
    }
    absolute
}

/// Says why the package's command `command` could not run when a `--volume` covers its
/// directory and does not hold it: the kernel only knows that the file is missing.
fn explain_hidden_command(
    error: sdk::Error,
    command: Option<&str>,
    host_dirs: &[wasmer_config::filesystem::MappedDirectory],
) -> Error {
    let message = match error {
        sdk::Error::Execution { message } => message,
        other => return other.into(),
    };
    let error = Error::msg(message);
    match command.and_then(|command| Some((command, hiding_mount(command, host_dirs)?))) {
        Some((command, mount)) => error.context(format!(
            "the package's command {command} is hidden by the volume mounted at {mount}"
        )),
        None => error,
    }
}

/// The guest path of the volume that covers `command`'s directory, unless the volume has a
/// file there too. A volume at `/` covers nothing: it is a layer of the root.
fn hiding_mount<'a>(
    command: &str,
    host_dirs: &'a [wasmer_config::filesystem::MappedDirectory],
) -> Option<&'a str> {
    let command = Path::new(command);
    let covering = host_dirs.iter().rfind(|dir| {
        Path::new(&dir.guest) != Path::new("/")
            && command
                .parent()
                .is_some_and(|parent| parent.starts_with(&dir.guest))
    })?;
    let file = covering
        .host
        .join(command.strip_prefix(&covering.guest).ok()?);
    // A symbolic link counts as a file: the guest may follow it where the host cannot.
    let missing =
        std::fs::symlink_metadata(file).is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
    missing.then_some(covering.guest.as_str())
}

/// Without a console, after how many `SIGINT`s (Ctrl-C) in a row that the guest leaves
/// unanswered `wasmer run` gives up on it and exits by itself. A press is unanswered when the next one finds it still pending,
/// or the kernel discarded it because every process it went to ignores `SIGINT`. A press that
/// finds the previous one taken starts the count again, so a guest that handles every Ctrl-C,
/// such as a shell or a REPL, is never cut short; one that ignores SIGINT, keeps it blocked, or
/// is stuck where it cannot take it, goes on the third.
///
/// Ctrl-C goes to the process group of the process `wasmer run` started, as standard input is
/// not the guest's terminal: a job a guest shell moved to a group of its own does not get it,
/// and does not count. On a console, `^C` is the guest's own: the terminal is raw, and the
/// console's line discipline sends SIGINT to its foreground process group.
const SIGINTS_TO_FORCE_EXIT: u32 = 3;

/// The guest ABI's `SIGINT` (Linux's numbering).
const GUEST_SIGINT: i32 = 2;

/// Counts the Ctrl-Cs in a row the guest left unanswered; see [`SIGINTS_TO_FORCE_EXIT`].
#[derive(Default)]
struct Interrupts {
    unanswered: u32,
    /// Whether the kernel left the last press pending, rather than discarding it.
    pending: bool,
}

impl Interrupts {
    /// A new Ctrl-C: whether it is the last one, so `wasmer run` exits instead of forwarding
    /// it.
    fn press(&mut self, process: &sdk::ProcessHandle) -> bool {
        let previous_unanswered =
            self.unanswered > 0 && (!self.pending || process.foreground_pending(GUEST_SIGINT));
        self.unanswered = match previous_unanswered {
            true => self.unanswered + 1,
            false => 1,
        };
        self.unanswered >= SIGINTS_TO_FORCE_EXIT
    }

    /// Forwards the press to the guest.
    fn forward(&mut self, process: &sdk::ProcessHandle) {
        self.pending = forward(process, GUEST_SIGINT, true);
    }
}

/// Raises this process's soft limit on open files to its hard limit, as servers that hold a
/// descriptor per client do: the machine holds host descriptors on behalf of every guest
/// process, a frozen memory image per process image (fork children share their parent's),
/// shared memory objects and the host files guests open, and the soft limit is often 1024
/// (systemd's default). A failure leaves the limit as it was.
#[cfg(unix)]
fn raise_open_file_limit() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid rlimit to fill.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return;
    }
    let wanted = limit.rlim_max;
    // macOS refuses a soft limit above `OPEN_MAX` (10240, <sys/syslimits.h>), whatever the
    // hard one.
    #[cfg(target_os = "macos")]
    let wanted = wanted.min(10240);
    if limit.rlim_cur >= wanted {
        return;
    }
    let raised = libc::rlimit {
        rlim_cur: wanted,
        rlim_max: limit.rlim_max,
    };
    // SAFETY: a valid rlimit, whose soft limit is at most its hard one.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raised) } != 0 {
        let err = io::Error::last_os_error();
        tracing::debug!(%err, "cannot raise the limit on open files");
    }
}

/// Every forwarder is retired before its run releases raw mode. Drop also aborts tasks
/// on an unexpected outer unwind; ordinary errors and guest panics use shutdown's join.
#[derive(Default)]
struct SignalForwarders(Vec<tokio::task::JoinHandle<()>>);

impl SignalForwarders {
    async fn shutdown(mut self) {
        for task in &self.0 {
            task.abort();
        }
        for task in self.0.drain(..) {
            let _ = task.await;
        }
    }
}
impl Drop for SignalForwarders {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// The host signals `wasmer run` forwards, registered before the guest starts and forwarded
/// once it has: signals that arrive in between wait in their streams.
#[cfg(unix)]
struct SignalStreams {
    streams: Vec<(i32, i32, bool, tokio::signal::unix::Signal)>,
    changes: Option<(HostTerminal, TerminalSignals)>,
}

/// Listens for the signals a terminal or supervisor sends `wasmer run`, to forward them to the
/// guest as signals from outside the machine ([`SignalStreams::forward_to`]). `^C` and `^\`
/// go to the foreground process group as a terminal sends them, the others to the process
/// `wasmer run` started, which is also its session leader, as `kill` and a hangup would. A
/// guest without a handler for a signal dies of it, and `wasmer run` then exits with the
/// guest's status, 128 + the signal.
///
/// With the host's `terminal` as the guest's console, the terminal is raw, so these come from
/// `kill` only: SIGINT and SIGQUIT go to the console's foreground group as its `^C` and `^\`
/// would, and SIGHUP hangs the console up, as the terminal went away. A new window size goes to
/// the console, and `wasmer` gives the terminal its settings back while it is stopped.
///
/// The handlers listen on the runtime's worker threads, so they work even when the thread driving
/// the guest is stuck; without a console, [`SIGINTS_TO_FORCE_EXIT`] is the way out then.
#[cfg(unix)]
fn listen_for_signals(
    runtime: &tokio::runtime::Handle,
    terminal: Option<HostTerminal>,
) -> io::Result<SignalStreams> {
    use tokio::signal::unix::{SignalKind, signal};

    // Host signal, its number in the guest's ABI, and whether a terminal sends it.
    const FORWARDED: [(i32, i32, bool); 6] = [
        (libc::SIGHUP, 1, false),
        (libc::SIGINT, GUEST_SIGINT, true),
        (libc::SIGQUIT, 3, true),
        (libc::SIGUSR1, 10, false),
        (libc::SIGUSR2, 12, false),
        (libc::SIGTERM, 15, false),
    ];

    let _context = runtime.enter();
    // Complete every fallible registration before starting any task.
    let streams = FORWARDED
        .into_iter()
        .map(|(host, guest, from_terminal)| {
            signal(SignalKind::from_raw(host)).map(|stream| (host, guest, from_terminal, stream))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let changes = match terminal {
        Some(terminal) => Some((terminal, TerminalSignals::new()?)),
        None => None,
    };
    Ok(SignalStreams { streams, changes })
}

#[cfg(unix)]
impl SignalStreams {
    /// Starts forwarding to `process`.
    fn forward_to(
        self,
        runtime: &tokio::runtime::Handle,
        process: sdk::ProcessHandle,
    ) -> SignalForwarders {
        let console = self.changes.is_some();
        let mut tasks = SignalForwarders::default();
        for (host, guest, from_terminal, mut stream) in self.streams {
            let process = process.clone();
            tasks.0.push(runtime.spawn(async move {
                let mut interrupts = Interrupts::default();
                while stream.recv().await.is_some() {
                    if console && host == libc::SIGHUP {
                        process.hang_up_console();
                        continue;
                    }
                    if console || guest != GUEST_SIGINT {
                        forward(&process, guest, from_terminal);
                        continue;
                    }
                    if interrupts.press(&process) {
                        std::process::exit(128 + GUEST_SIGINT);
                    }
                    interrupts.forward(&process);
                }
            }));
        }
        if let Some((terminal, mut changes)) = self.changes {
            tasks.0.push(runtime.spawn(async move {
                loop {
                    if let Err(err) = changes.recv().await {
                        tracing::warn!(%err, "cannot forward terminal changes");
                        break;
                    }
                    let size = terminal.size();
                    if let Err(err) = process.resize_terminal(size.cols.into(), size.rows.into()) {
                        tracing::warn!(%err, "cannot resize the guest's console");
                    }
                }
            }));
        }
        tasks
    }
}

/// Ctrl-C, registered before the guest starts; see the Unix version.
#[cfg(windows)]
struct SignalStreams(tokio::signal::windows::CtrlC);

#[cfg(windows)]
fn listen_for_signals(runtime: &tokio::runtime::Handle) -> io::Result<SignalStreams> {
    let _context = runtime.enter();
    Ok(SignalStreams(tokio::signal::windows::ctrl_c()?))
}

/// Forwards Ctrl-C as `SIGINT`; see the Unix version. Exits with 3, as the C runtime does.
#[cfg(windows)]
impl SignalStreams {
    fn forward_to(
        self,
        runtime: &tokio::runtime::Handle,
        process: sdk::ProcessHandle,
    ) -> SignalForwarders {
        let mut ctrl_c = self.0;
        SignalForwarders(vec![runtime.spawn(async move {
            let mut interrupts = Interrupts::default();
            while ctrl_c.recv().await.is_some() {
                if interrupts.press(&process) {
                    std::process::exit(3);
                }
                interrupts.forward(&process);
            }
        })])
    }
}

/// Sends `sig` to the guest; for a terminal's signal, returns whether some process has it
/// pending now.
fn forward(process: &sdk::ProcessHandle, sig: i32, terminal: bool) -> bool {
    tracing::debug!(sig, "forwarding a host signal to the guest");
    let sent = match terminal {
        true => process.signal_foreground(sig),
        false => process.signal(sig).map(|()| false),
    };
    sent.unwrap_or_else(|err| {
        tracing::warn!(sig, %err, "cannot forward a signal to the guest");
        false
    })
}

#[cfg(test)]
mod tests {
    use super::{InboundRules, hiding_mount, outbound_patterns};
    use wasmer_config::filesystem::MappedDirectory;
    use wasmer_config::network_rules::{Direction, Ruleset};
    use wasmer_sdk::{Direction as SdkDirection, NetworkRules as _};

    #[test]
    fn only_a_volume_without_the_command_hides_it() {
        let host = tempfile::tempdir().unwrap();
        std::fs::write(host.path().join("present"), "").unwrap();
        let mounts = |guests: &[&str]| {
            guests
                .iter()
                .map(|guest| MappedDirectory {
                    host: host.path().to_owned(),
                    guest: (*guest).to_owned(),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            hiding_mount("/bin/missing", &mounts(&["/bin"])),
            Some("/bin")
        );
        assert_eq!(hiding_mount("/bin/present", &mounts(&["/bin"])), None);
        assert_eq!(hiding_mount("/bin/missing", &mounts(&["/", "/data"])), None);
    }

    #[test]
    fn inbound_rules_keep_v1_inbound_checks_and_leave_outbound_to_the_policy() {
        let rules = "ipv4:allow=127.0.0.0/8:{0,8000-9000}/in,ipv4:allow=192.0.2.0/24:443/out,ipv4:deny=192.0.2.20:443,ipv6:allow=[::1]:8080,ipv6:deny=[::1]:8081";
        let old: Ruleset = rules.parse().unwrap();
        let new = InboundRules(rules.parse().unwrap());
        for (address, allowed) in [
            ("127.0.0.1:0", true),
            ("127.0.0.1:8080", true),
            ("192.0.2.10:443", false),
            ("[::1]:8080", true),
            ("[::1]:8081", false),
            ("[::ffff:127.0.0.1]:8080", false),
        ] {
            let address = address.parse().unwrap();
            assert_eq!(old.allows_socket(address, Direction::Inbound), allowed);
            assert_eq!(new.allows_socket(address, SdkDirection::Inbound), allowed);
            assert!(new.allows_socket(address, SdkDirection::Outbound));
        }
        assert!(new.allows_domain("anything.test"));
    }

    #[test]
    fn outbound_rules_become_policy_patterns() {
        let rules: Ruleset = "ipv4:allow=127.0.0.0/8:{0,8000-9000}/in,\
            ipv4:allow=192.0.2.0/24:443/out,ipv4:deny=192.0.2.20:443,\
            ipv4:allow=*:{53,80-81},ipv6:allow=[::1]:8080,ipv6:deny=2001:db8::/32:*/out,\
            dns:allow={*.example.test,*wasmer.io}:443,dns:allow=localhost:*,\
            dns:deny=blocked.example.test:443"
            .parse()
            .unwrap();
        let (allow, deny) = outbound_patterns(&rules);
        assert_eq!(
            allow,
            [
                "192.0.2.0/24:443",
                "0.0.0.0/0:53",
                "0.0.0.0/0:80-81",
                "[::1]:8080",
                "*.example.test:443",
                "wasmer.io:443",
                "*.wasmer.io:443",
                "localhost",
            ]
        );
        assert_eq!(
            deny,
            ["192.0.2.20:443", "[2001:db8::/32]", "blocked.example.test"]
        );
        wasmer_sdk::net::Policy::new()
            .allow(allow)
            .deny(deny)
            .check()
            .unwrap();
    }
}
