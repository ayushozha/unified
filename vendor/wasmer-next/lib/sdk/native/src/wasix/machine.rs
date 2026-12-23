//! What each command's machine gets from its sandbox (host mounts, extra commands, network
//! rules, published ports and auto-publishing) and from the sandbox's [`Wasix`] (user, init,
//! `uname`, DNS and the v1 HTTP client).
use crate::{
    AutoPublish, Error, MountMode, PortProtocol, Result, sandbox::Resources, wasix::Wasix,
};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};
use wasix_runtime::{Dns, NetworkPolicy as NetworkRules, Uname};

/// A host directory mounted into every command's machine.
#[derive(Clone, Debug)]
pub(crate) struct HostMount {
    /// An absolute guest path; `/` makes the directory a root layer.
    pub(crate) guest: String,
    pub(crate) host: PathBuf,
    pub(crate) read_only: bool,
}

/// A sandbox's [`Resources`] and its [`Wasix`], checked once, as every command's machine
/// applies them.
#[derive(Clone, Debug)]
pub(crate) struct MachineConfig {
    /// `None` keeps the kernel's default user.
    pub(crate) user: Option<wasix_runtime::Credentials>,
    pub(crate) init: bool,
    pub(crate) uname: Uname,
    pub(crate) dns: Dns,
    pub(crate) host_mounts: Vec<HostMount>,
    /// Whether `/workspace` is mounted.
    pub(crate) workspace: bool,
    /// Commands installed ahead of every package's.
    pub(crate) commands: Vec<(String, wasix_runtime::OwnedBuffer)>,
    pub(crate) rules: Option<Arc<dyn NetworkRules>>,
    pub(crate) publications: Vec<(SocketAddr, u16, PortProtocol)>,
    /// What the default network auto-publishes.
    pub(crate) auto_publish: wasix_runtime::AutoPublish,
    pub(crate) wasix1_http_client: bool,
    /// The kernel's own host network ([`crate::net::Network::host`]).
    pub(crate) native_network: bool,
    /// No exit, loopback only ([`crate::net::Network::offline`]).
    pub(crate) offline: bool,
    /// The embedder's own namespace ([`crate::net::Network::namespace`]).
    pub(crate) namespace: Option<crate::net::Namespace>,
    /// The network's layers, innermost first.
    #[cfg_attr(all(feature = "sys", not(unix)), allow(dead_code))]
    pub(crate) layers: Vec<NetLayer>,
}

/// One layer of a sandbox's network, parsed.
#[derive(Clone, Debug)]
#[cfg_attr(all(feature = "sys", not(unix)), allow(dead_code))]
pub(crate) enum NetLayer {
    Policy(crate::net::Rules),
    Routes(crate::net::RouteTable),
}

impl MachineConfig {
    /// Checks the sandbox's `resources`, the options of its `wasix` and the layers of its
    /// network (`layers`, innermost first, around `exit`).
    pub(crate) fn new(
        resources: Resources,
        exit: &crate::net::Exit,
        layers: &[crate::net::Layer],
        wasix: Wasix,
    ) -> Result<Self> {
        use crate::net::{Exit, Layer};
        let native_network = matches!(exit, Exit::Host);
        let offline = matches!(exit, Exit::Offline);
        let namespace = match exit {
            Exit::Namespace(net) => Some(net.clone()),
            _ => None,
        };
        // The namespace already has its policy; a second one would silently do nothing.
        if namespace.is_some() && resources.rules.is_some() {
            return Err(Error::InvalidArgument {
                message: "a `namespace()` network brings its own rules".into(),
            });
        }
        let user = match wasix.user {
            // `(uid_t)-1` means "unchanged" to `setreuid` and friends, never an id.
            Some((uid, gid)) if uid == u32::MAX || gid == u32::MAX => {
                return Err(Error::InvalidArgument {
                    message: format!("{uid}:{gid} is not a user: (uid_t)-1 is not an id"),
                });
            }
            Some((uid, gid)) => Some(wasix_runtime::Credentials::new(uid, gid)),
            None => None,
        };
        #[cfg(not(all(feature = "sys", unix)))]
        if wasix.dns == Dns::Host {
            return Err(Error::CapabilityUnavailable {
                capability: "the host's name servers need a native client on Unix",
            });
        }
        let host_mounts = resources
            .host_mounts
            .into_iter()
            .map(|(guest, host, mode)| {
                validate_host_mount(&guest, &host, mode, resources.workspace)
            })
            .collect::<Result<_>>()?;
        let commands = resources
            .commands
            .into_iter()
            .map(|(name, wasm)| {
                if matches!(name.as_str(), "" | "." | "..") || name.contains(['/', '\0']) {
                    return Err(Error::InvalidArgument {
                        message: format!("`{name}` is not a command name: it must be a file name"),
                    });
                }
                Ok((name, wasix_runtime::OwnedBuffer::from_bytes(wasm)))
            })
            .collect::<Result<_>>()?;
        if !resources.publications.is_empty() && !native_network {
            return Err(Error::InvalidArgument {
                message: "published ports need the `host()` network".into(),
            });
        }
        if resources.auto_publish != AutoPublish::Off && !native_network {
            return Err(Error::InvalidArgument {
                message: "auto-publishing needs the `host()` network".into(),
            });
        }
        // A provider is handed the guest's binds and connections where a layer does not
        // see them.
        if !layers.is_empty() && !(native_network || offline) {
            return Err(Error::InvalidArgument {
                message: "a policy or a route wraps `host()` or `offline()`, not a provider \
                          or no network"
                    .into(),
            });
        }
        if layers.iter().any(|layer| matches!(layer, Layer::Routes(_))) {
            #[cfg(all(feature = "sys", not(unix)))]
            return Err(Error::CapabilityUnavailable {
                capability: "network routes need a native client on Unix",
            });
            // A route answers for a name by answering the name's DNS question.
            #[cfg(any(unix, not(feature = "sys")))]
            if wasix.dns != Dns::Builtin {
                return Err(Error::InvalidArgument {
                    message: "`Network::route` answers for a name through the sandbox's own \
                              DNS server, so it needs `Dns::Builtin`"
                        .into(),
                });
            }
        }
        let layers = layers
            .iter()
            .map(|layer| {
                Ok(match layer {
                    Layer::Policy(policy) => NetLayer::Policy(policy.compile()?),
                    Layer::Routes(routes) => NetLayer::Routes(routes.compile()?),
                })
            })
            .collect::<Result<_>>()?;
        let auto_publish = {
            use wasix_runtime::HostAddr;
            let (loopback, other) = match resources.auto_publish {
                AutoPublish::Off => (None, None),
                AutoPublish::Loopback => (Some(HostAddr::Loopback), Some(HostAddr::Loopback)),
                AutoPublish::SameAddress => (Some(HostAddr::Loopback), Some(HostAddr::Unspecified)),
            };
            wasix_runtime::AutoPublish {
                loopback,
                other,
                strict: true,
            }
        };
        Ok(Self {
            user,
            init: wasix.init,
            uname: wasix.uname,
            dns: wasix.dns,
            host_mounts,
            workspace: resources.workspace,
            commands,
            rules: resources.rules,
            publications: resources.publications,
            auto_publish,
            wasix1_http_client: wasix.http_client,
            native_network,
            offline,
            namespace,
            layers,
        })
    }
}

fn validate_host_mount(
    guest: &Path,
    host: &Path,
    mode: MountMode,
    workspace: bool,
) -> Result<HostMount> {
    if !guest.has_root() {
        return Err(Error::InvalidGuestPath {
            path: guest.to_owned(),
            message: "mount paths must be absolute".to_owned(),
        });
    }
    let guest_path = crate::fs::validate_guest_path(guest)?;
    if workspace && guest_path == Path::new("/workspace") {
        return Err(Error::InvalidGuestPath {
            path: guest.to_owned(),
            message: "`/workspace` is the sandbox's own; turn it off with \
                      `SandboxBuilder::workspace(false)` to mount over it"
                .to_owned(),
        });
    }
    let guest = guest_path
        .to_str()
        .ok_or_else(|| Error::InvalidGuestPath {
            path: guest.to_owned(),
            message: "guest paths must be UTF-8".to_owned(),
        })?
        .to_owned();
    let host = host
        .canonicalize()
        .ok()
        .filter(|host| host.is_dir())
        .ok_or_else(|| Error::InvalidArgument {
            message: format!("`{}` is not a host directory", host.display()),
        })?;
    Ok(HostMount {
        guest,
        host,
        read_only: mode == MountMode::ReadOnly,
    })
}

impl MachineConfig {
    /// Applies the sandbox's options to one command's machine. DNS, rules, published ports
    /// and auto-publishing are the network's, which the sandbox builds once
    /// (`sandbox_network`).
    pub(crate) fn configure(
        &self,
        builder: wasix_runtime::MachineBuilder,
        runtime: &Arc<dyn crate::Runtime>,
    ) -> wasix_runtime::MachineBuilder {
        let mut builder = builder.init(self.init).uname(self.uname.clone());
        if let Some(user) = &self.user {
            builder = builder.user(user.clone());
        }
        if self.wasix1_http_client {
            builder = builder.wasix1_http_provider(Arc::new(GuestHttp(runtime.http_client())));
        }
        builder
    }
}

/// Runs a command's guest threads on stacks of the size its extensions asked for
/// ([`crate::CommandScope::guest_stack_size`]), and everything else as the client's host
/// does.
#[cfg(feature = "sys")]
pub(crate) struct GuestStacks {
    host: Arc<dyn wasix_runtime::Host>,
    runtime: tokio::runtime::Handle,
    bytes: usize,
}

#[cfg(feature = "sys")]
impl GuestStacks {
    /// What Rust gives a thread that asks for no size.
    const DEFAULT_BYTES: usize = 2 * 1024 * 1024;

    /// The executor of a machine whose guest threads get `bytes` of stack. `None` on an
    /// injected runtime, whose host starts its threads itself.
    pub(crate) fn executor(
        services: &crate::service::Services,
        bytes: usize,
    ) -> Option<Arc<dyn wasix_runtime::Executor>> {
        let runtime = services.tokio_handle()?;
        Some(Arc::new(Self {
            host: services.host(),
            runtime,
            bytes: bytes.max(Self::DEFAULT_BYTES),
        }))
    }
}

#[cfg(feature = "sys")]
impl wasix_runtime::Executor for GuestStacks {
    fn spawn_local(&self, future: wasix_runtime::LocalFuture<'static, ()>) {
        self.host.executor().spawn_local(future);
    }

    fn spawn_blocking(
        &self,
        work: Box<dyn FnOnce() + Send>,
    ) -> wasix_runtime::LocalFuture<'static, ()> {
        self.host.executor().spawn_blocking(work)
    }

    fn spawn_thread(&self, start: wasix_runtime::ThreadStart) -> std::io::Result<()> {
        // As the client's host starts a guest thread: on the client's runtime, whose
        // workers drive its I/O, and in a local set, since a guest's futures are not `Send`.
        let runtime = self.runtime.clone();
        std::thread::Builder::new()
            .name("wasixv2-guest".into())
            .stack_size(self.bytes)
            .spawn(move || {
                let local = tokio::task::LocalSet::new();
                runtime.block_on(local.run_until(start()));
            })?;
        Ok(())
    }
}

/// The WASIX v1 HTTP client imports, sending through the client's HTTP client. Like v1,
/// it keeps that client's timeouts and redirects and reports no redirect list; it may
/// reach any host.
struct GuestHttp(Arc<dyn wasmer_package::http::HttpClient + Send + Sync>);

impl wasix_runtime::wasix1_http::HttpProvider for GuestHttp {
    fn send(
        &self,
        request: wasix_runtime::wasix1_http::Request,
    ) -> wasix_runtime::LocalFuture<
        '_,
        std::result::Result<wasix_runtime::wasix1_http::Response, String>,
    > {
        Box::pin(async move {
            let url = request.url.parse().map_err(|e| format!("{e}"))?;
            let method =
                http::Method::from_bytes(request.method.as_bytes()).map_err(|e| e.to_string())?;
            let mut headers = http::HeaderMap::new();
            for (name, value) in request.headers {
                let name =
                    http::HeaderName::from_bytes(name.as_bytes()).map_err(|e| e.to_string())?;
                let value = http::HeaderValue::from_bytes(&value).map_err(|e| e.to_string())?;
                headers.append(name, value);
            }
            let response = self
                .0
                .request(wasmer_package::http::HttpRequest {
                    url,
                    method,
                    headers,
                    body: request.body,
                    options: wasmer_package::http::HttpRequestOptions::default(),
                })
                .await
                .map_err(|e| e.to_string())?;
            Ok(wasix_runtime::wasix1_http::Response {
                status: response.status.as_u16(),
                headers: response
                    .headers
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.as_bytes().to_vec()))
                    .collect(),
                body: response.body.unwrap_or_default(),
                redirect_urls: None,
            })
        })
    }
}
