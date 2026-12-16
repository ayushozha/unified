use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use clap::Parser;
use indexmap::IndexMap;
use url::Url;
use wasmer_config::{
    filesystem::{MAPPED_CURRENT_DIR_DEFAULT_PATH, MappedDirectory},
    package::PackageSource,
};
use wasmer_sdk as sdk;

use crate::{
    config::WasmerEnv,
    utils::{GuestUser, PublishedPort, parse_envvar, parse_publish, parse_user, parse_volume},
};

/// What `--dns` picks (see [`Wasi::dns`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum DnsMode {
    #[default]
    Builtin,
    Host,
    None,
}

/// What `--auto-publish` picks (see [`Wasi::auto_publish`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum AutoPublishMode {
    /// On the host address the program binds: loopback on host loopback, any other address
    /// (0.0.0.0 included) on all the host's addresses.
    #[default]
    Same,
    /// On host loopback, whatever address the program binds.
    Loopback,
    /// Nowhere: the program's ports are reached only through `--publish`.
    Off,
}

#[derive(Debug, Parser, Clone, Default)]
/// WASI Options
pub struct Wasi {
    /// Map a host directory to a different location for the Wasm module
    #[clap(
        long = "volume",
        name = "[HOST_DIR:]GUEST_DIR",
        value_parser = parse_volume,
    )]
    pub(crate) volumes: Vec<MappedDirectory>,

    /// Set the program's initial working directory to this absolute guest path.
    #[clap(long = "cwd")]
    pub(crate) cwd: Option<PathBuf>,

    /// Pass custom environment variables
    #[clap(
        long = "env",
        name = "KEY=VALUE",
        value_parser=parse_envvar,
    )]
    pub(crate) env_vars: Vec<(String, String)>,

    /// Load environment variables from a dotenv file.
    #[clap(long = "env-file", name = "PATH")]
    pub(crate) env_file: Option<PathBuf>,

    /// Forward all host env variables to guest
    #[clap(long, env)]
    pub(crate) forward_host_env: bool,

    /// A package whose commands go in /bin and /usr/bin and whose volumes are mounted, under
    /// the program's own (repeatable; earlier ones win).
    ///
    /// A registry name, a `.webc` file, or a directory with a `wasmer.toml`. A path that is
    /// also a package name, such as `mypkg`, is the name: write `./mypkg`. A `.webc` file
    /// that names its package, as one downloaded from the registry does, also wins over the
    /// registry when the program's dependencies are resolved. Any other
    /// directory is a local registry, laid out `<namespace>/<name>/<version>.webc`: it adds
    /// no commands, and the names given to `--use` and the program's dependencies are looked
    /// up there before the registry.
    #[clap(long = "use", name = "USE", value_parser = UsedPackage::parse)]
    pub(crate) uses: Vec<UsedPackage>,

    /// Deprecated: give the `.webc` file or the local registry directory to `--use`.
    #[clap(long = "include-webc", name = "WEBC", hide = true)]
    pub(super) include_webcs: Vec<PathBuf>,

    /// Resolve only from local sources (the `.webc` files and local registries given to
    /// `--use`, filesystem paths), never the registry. Needed offline, where a registry query
    /// would fail resolution.
    #[clap(long = "offline")]
    pub(super) offline: bool,

    /// List of injected atoms
    #[clap(long = "map-command", name = "MAPCMD")]
    pub(super) map_commands: Vec<String>,

    /// Enable networking with the host network.
    ///
    /// Programs on the WASIX v2 kernel always reach the host's network for outgoing
    /// connections, so plain `--net` changes nothing; the host reaches their listeners through
    /// `--auto-publish` (on by default) and `--publish`. `--net=<RULES>` restricts socket
    /// addresses and DNS names: its outbound rules are `--net-allow` and `--net-deny`
    /// patterns, and with it nothing they leave out is reached.
    #[clap(long = "net", require_equals = true)]
    // Note that when --net is passed to the cli, the first Option will be initialized: Some(None)
    // and when --net=<ruleset> is specified, the inner Option will be initialized: Some(Some(ruleset))
    pub networking: Option<Option<String>>,

    /// Let programs reach only what a pattern matches, of names and addresses. A pattern is
    /// `[tcp://|udp://]TARGET[:PORTS]`: the target is a name, `*.name`, `*`, an IP address, a
    /// CIDR block, `[ipv6]`, or one of `private`, `loopback` and `link-local`; the ports are
    /// one port or `FIRST-LAST`. A name admits its DNS question and connections to the
    /// addresses it was answered with. Give the flag once per pattern, or separate patterns
    /// with commas. A refused connection fails with EPERM in the program.
    #[clap(long = "net-allow", name = "ALLOW", value_delimiter = ',')]
    pub(crate) net_allow: Vec<String>,

    /// Refuse what a pattern matches (see `--net-allow`), whatever `--net-allow` admits.
    /// `private` is 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 and fc00::/7 only: not the
    /// host's loopback (which programs reach at the gateway address 10.0.2.2), not
    /// link-local addresses such as the cloud metadata address 169.254.169.254, and not
    /// 100.64.0.0/10. `--net-deny private,loopback,link-local` refuses all but the last.
    #[clap(long = "net-deny", name = "DENY", value_delimiter = ',')]
    pub(crate) net_deny: Vec<String>,

    /// Answer `http://HOST` for programs by sending each request on to `URL`, from the host:
    /// `--net-route deb.debian.org=https://mirror.example`. `HOST` is a name, or `*.name` for
    /// the names under it, with `:PORT` when the route is not for port 80; `https://HOST`
    /// still reaches the real host. The requests leave outside `--net-allow` and
    /// `--net-deny`, so a route reaches what programs otherwise cannot. Give the flag once
    /// per route.
    #[clap(long = "net-route", name = "HOST=URL")]
    pub(crate) net_route: Vec<String>,

    /// Forward connections to a host port to a port the guest listens on, as
    /// `[HOST_IP:]HOST_PORT:GUEST_PORT`, or with `/udp` datagrams to the UDP socket the guest
    /// binds there, whose replies leave from the host port. The host address defaults to
    /// 127.0.0.1.
    #[clap(
        long = "publish",
        name = "[HOST_IP:]HOST_PORT:GUEST_PORT[/udp]",
        value_parser = parse_publish
    )]
    pub(crate) publish: Vec<PublishedPort>,

    /// Mirror each port a program on the WASIX v2 kernel listens on, and each UDP port it
    /// binds, on the same host port: `same` on the host address the program binds (127.0.0.1
    /// stays on host loopback, 0.0.0.0 takes all the host's addresses), `loopback` on host
    /// loopback, `off` nowhere. When the host cannot take a port the program chose, its
    /// `listen` (or `bind`) fails as on the host. A port given to `--publish` is left to it.
    #[clap(long = "auto-publish", value_enum, default_value_t = AutoPublishMode::Same)]
    pub(crate) auto_publish: AutoPublishMode,

    /// Where programs on the WASIX v2 kernel resolve names: `builtin`, the machine's own DNS
    /// server at 10.0.2.3, which answers from the host's resolver (its hosts file and name
    /// servers, a local stub resolver included); `host`, the host's name servers asked
    /// directly; `none`, only the guest's `/etc/hosts`.
    #[clap(long = "dns", value_enum, default_value_t = DnsMode::Builtin)]
    pub(crate) dns: DnsMode,

    /// Run the guest as `UID[:GID]` (numeric; the gid defaults to the uid), which also owns
    /// the guest's filesystems. uid 0 is root and holds every capability, so permission checks
    /// that would stop other users pass. The default is 1:1.
    #[clap(long = "user", name = "UID[:GID]", value_parser = parse_user)]
    pub(crate) user: Option<GuestUser>,

    /// The host name the guest sees (`uname -n`).
    #[clap(long = "hostname")]
    pub(crate) hostname: Option<String>,

    /// The NIS domain name the guest sees (`getdomainname`).
    #[clap(long = "domainname")]
    pub(crate) domainname: Option<String>,

    /// The kernel release the guest sees (`uname -r`), e.g. for programs that insist on
    /// another Linux version. The default is the Linux version of the UAPI headers WASIX v2's
    /// libc ships.
    #[clap(long = "uname-release")]
    pub(crate) uname_release: Option<String>,

    /// The kernel version the guest sees (`uname -v`).
    #[clap(long = "uname-version")]
    pub(crate) uname_version: Option<String>,

    /// The machine the guest sees (`uname -m`); the default is `wasm32`.
    #[clap(long = "uname-machine")]
    pub(crate) uname_machine: Option<String>,

    /// Boot the machine without an init: the program runs as pid 1 with no parent, and orphans
    /// are reaped as they exit. By default a built-in init is pid 1 and the program its child.
    #[clap(long = "no-init")]
    pub(crate) no_init: bool,

    /// Keeps standard input, output and error plain streams even on a terminal. By default a
    /// terminal on standard input becomes the guest's console: the terminal is in raw mode while
    /// the guest runs, and the guest's line discipline does echo, line editing and `^C`.
    #[clap(long = "no-tty")]
    pub no_tty: bool,

    /// Enables or disables asynchronous threading.
    ///
    /// If omitted, the runtime default is used.
    #[clap(
        long = "enable-async-threads",
        require_equals = true,
        default_missing_value = "true",
        num_args = 0..=1,
        action = clap::ArgAction::Set
    )]
    pub enable_async_threads: Option<bool>,

    /// Enables an exponential backoff (measured in milli-seconds) of
    /// the process CPU usage when there are no active run tokens (when set
    /// holds the maximum amount of time that it will pause the CPU)
    /// (default = off)
    #[clap(long = "enable-cpu-backoff")]
    pub enable_cpu_backoff: Option<u64>,

    /// Allow instances to send http requests.
    ///
    /// Access to domains is granted by default.
    #[clap(long)]
    pub http_client: bool,

    /// Require WASI modules to only import 1 version of WASI.
    #[clap(long = "deny-multiple-wasi-versions")]
    pub deny_multiple_wasi_versions: bool,

    /// Disable the cache for the compiled modules.
    ///
    /// Cache is used to speed up the loading of modules, as the
    /// generated artifacts are cached.
    #[clap(long = "disable-cache")]
    disable_cache: bool,
}

/// Environment variables are arbitrary byte strings on unix, but `Wasi` stores
/// them as `String`, so reject the ones that cannot be represented.
pub(super) fn utf8_env_part(part: OsString) -> Result<String> {
    part.into_string()
        .map_err(|part| anyhow::anyhow!("environment variable is not valid UTF-8: {part:?}"))
}

/// What a `--use` value names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UsedPackage {
    /// A package found by name: in a local registry or `.webc` file given to `--use`, else
    /// in the registry.
    Registry(String),
    /// A `.webc` file.
    Webc(PathBuf),
    /// A directory with a `wasmer.toml`.
    Dir(PathBuf),
    /// A directory laid out `<namespace>/<name>/<version>.webc`.
    LocalRegistry(PathBuf),
}

impl UsedPackage {
    /// A package name or URL is a name, kept as given, even where a file or directory has
    /// that path: `wasmer/coreutils` in a local registry's root, say. Anything else, a name
    /// ending in `.webc` included, is a path.
    fn parse(value: &str) -> Result<Self> {
        let parsed = value.parse::<PackageSource>();
        let name = match &parsed {
            Ok(PackageSource::Url(_)) => true,
            Ok(PackageSource::Ident(_)) => !value.ends_with(".webc"),
            Ok(PackageSource::Path(_)) | Err(_) => false,
        };
        if name {
            return Ok(Self::Registry(value.to_owned()));
        }
        let path = Path::new(value);
        if path.is_file() {
            Ok(Self::Webc(path.to_path_buf()))
        } else if path.join("wasmer.toml").is_file() {
            Ok(Self::Dir(path.to_path_buf()))
        } else if path.is_dir() {
            Ok(Self::LocalRegistry(path.to_path_buf()))
        } else {
            parsed?;
            bail!("no such file or directory")
        }
    }

    /// Where the package that this adds loads from. A local registry adds none.
    pub(super) fn source(&self) -> Option<sdk::PackageSource> {
        match self {
            Self::Registry(name) => Some(sdk::PackageSource::registry(name.clone())),
            Self::Webc(path) | Self::Dir(path) => Some(sdk::PackageSource::path(path.clone())),
            Self::LocalRegistry(_) => None,
        }
    }
}

impl std::fmt::Display for UsedPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Registry(name) => f.write_str(name),
            Self::Webc(path) | Self::Dir(path) | Self::LocalRegistry(path) => {
                write!(f, "{}", path.display())
            }
        }
    }
}

impl Wasi {
    /// Whether this run reads compiled modules from the cache on disk, and writes them to it.
    pub(crate) fn uses_module_cache(&self, rt: &crate::backend::RuntimeOptions) -> bool {
        !self.disable_cache && rt.compiler_debug_dir.is_none()
    }

    /// What names are looked up in before the registry: `--include-webc`'s paths, and the
    /// `.webc` files and local registries given to `--use`.
    pub(super) fn local_packages(&self) -> Vec<PathBuf> {
        let used = self.uses.iter().filter_map(|used| match used {
            UsedPackage::Webc(path) | UsedPackage::LocalRegistry(path) => Some(path),
            UsedPackage::Registry(_) | UsedPackage::Dir(_) => None,
        });
        self.include_webcs.iter().chain(used).cloned().collect()
    }

    pub(crate) fn resolved_env_vars(&self) -> Result<Vec<(String, String)>> {
        let mut env = IndexMap::new();
        if let Some(path) = &self.env_file {
            let entries = dotenvy::from_path_iter(path)
                .with_context(|| format!("Could not read env file '{}'", path.display()))?;
            for entry in entries {
                let (key, value) = entry
                    .with_context(|| format!("Could not parse env file '{}'", path.display()))?;
                env.insert(key, value);
            }
        }
        for (key, value) in &self.env_vars {
            env.insert(key.clone(), value.clone());
        }
        Ok(env.into_iter().collect())
    }

    /// Every `--volume` with its host directory resolved, and whether one maps
    /// the current directory, which goes to `/home`.
    pub fn build_mapped_directories(&self) -> Result<(bool, Vec<MappedDirectory>), anyhow::Error> {
        let mut mapped_dirs = Vec::new();
        let mut have_current_dir = false;
        for MappedDirectory { host, guest } in &self.volumes {
            let resolved_host = host.canonicalize().with_context(|| {
                format!(
                    "could not canonicalize path for argument '--volume {}:{}'",
                    host.display(),
                    guest,
                )
            })?;

            let mapping = if guest == "." {
                if have_current_dir {
                    bail!(
                        "Cannot pre-open the current directory twice: '--volume=.' must only be specified once"
                    );
                }
                have_current_dir = true;
                MappedDirectory {
                    host: resolved_host,
                    guest: MAPPED_CURRENT_DIR_DEFAULT_PATH.to_string(),
                }
            } else {
                MappedDirectory {
                    host: resolved_host,
                    guest: guest.clone(),
                }
            };
            mapped_dirs.push(mapping);
        }

        Ok((have_current_dir, mapped_dirs))
    }

    /// The registry's GraphQL endpoint: `--registry`, else the config file's.
    pub(super) fn graphql_endpoint(&self, env: &WasmerEnv) -> Result<Url> {
        if let Ok(endpoint) = env.registry_endpoint() {
            return Ok(endpoint);
        }

        let config = env.config()?;
        let graphql_endpoint = config.registry.get_graphql_url();
        let graphql_endpoint = graphql_endpoint
            .parse()
            .with_context(|| format!("Unable to parse \"{graphql_endpoint}\" as a URL"))?;

        Ok(graphql_endpoint)
    }
}

/// Registry tokens by host, for package downloads.
pub(super) fn tokens_by_authority(env: &WasmerEnv) -> Result<HashMap<String, String>> {
    let mut tokens = HashMap::new();
    let config = env.config()?;

    for credentials in config.registry.tokens {
        if let Ok(url) = Url::parse(&credentials.registry)
            && url.has_authority()
        {
            tokens.insert(url.authority().to_string(), credentials.token);
        }
    }

    if let (Ok(current_registry), Some(token)) = (env.registry_endpoint(), env.token())
        && current_registry.has_authority()
    {
        tokens.insert(current_registry.authority().to_string(), token);
    }

    // Note: The global wasmer.toml config file stores URLs for the GraphQL
    // endpoint, however that's often on the backend (i.e.
    // https://registry.wasmer.io/graphql) and we also want to use the same API
    // token when sending requests to the frontend (e.g. downloading a package
    // using the `Accept: application/webc` header).
    //
    // As a workaround to avoid needing to query *all* backends to find out
    // their frontend URL every time the `wasmer` CLI runs, we'll assume that
    // when a backend is called something like `registry.wasmer.io`, the
    // frontend will be at `wasmer.io`. This works everywhere except for people
    // developing the backend locally... Sorry, Ayush.

    let mut frontend_tokens = HashMap::new();
    for (hostname, token) in &tokens {
        if let Some(frontend_url) = hostname.strip_prefix("registry.")
            && !tokens.contains_key(frontend_url)
        {
            frontend_tokens.insert(frontend_url.to_string(), token.clone());
        }
    }
    tokens.extend(frontend_tokens);

    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_takes_names_webc_files_and_directories() {
        let temporary = tempfile::tempdir().unwrap();
        let webc = temporary.path().join("tools.webc");
        std::fs::write(&webc, "").unwrap();
        let package = temporary.path().join("package");
        std::fs::create_dir(&package).unwrap();
        std::fs::write(package.join("wasmer.toml"), "").unwrap();
        let registry = temporary.path().join("registry");
        std::fs::create_dir(&registry).unwrap();
        let parse = |path: &Path| UsedPackage::parse(path.to_str().unwrap());

        let uses = [&webc, &package, &registry].map(|path| parse(path).unwrap());
        assert_eq!(
            uses,
            [
                UsedPackage::Webc(webc.clone()),
                UsedPackage::Dir(package),
                UsedPackage::LocalRegistry(registry.clone()),
            ]
        );
        // A name is kept as given, and a path that does not exist is no name.
        assert_eq!(
            UsedPackage::parse("python/python@3.13.5").unwrap(),
            UsedPackage::Registry("python/python@3.13.5".to_owned())
        );
        assert!(parse(&temporary.path().join("missing.webc")).is_err());
        assert!(UsedPackage::parse("missing.webc").is_err());
        // A name wins over the directory of that path, and `./` makes it the path. Unit tests
        // run in the package's root, where `src` is a directory.
        assert_eq!(
            UsedPackage::parse("src").unwrap(),
            UsedPackage::Registry("src".to_owned())
        );
        assert_eq!(
            UsedPackage::parse("./src").unwrap(),
            UsedPackage::LocalRegistry("./src".into())
        );

        // Names are looked up in `.webc` files and local registries, after `--include-webc`'s.
        let included = temporary.path().join("included.webc");
        let wasi = Wasi {
            uses: uses.into(),
            include_webcs: vec![included.clone()],
            ..Default::default()
        };
        assert_eq!(wasi.local_packages(), [included, webc, registry]);
    }

    #[test]
    fn env_file_is_merged_and_explicit_env_wins() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("runtime.env");
        std::fs::write(&path, "FROM_FILE=yes\nSHARED=file\n").unwrap();
        let wasi = Wasi {
            env_file: Some(path),
            env_vars: vec![("SHARED".to_owned(), "explicit".to_owned())],
            ..Default::default()
        };

        assert_eq!(
            wasi.resolved_env_vars().unwrap(),
            [
                ("FROM_FILE".to_owned(), "yes".to_owned()),
                ("SHARED".to_owned(), "explicit".to_owned()),
            ]
        );
    }
}
