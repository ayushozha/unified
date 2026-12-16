//! The [`wasmer_sdk::Runtime`] for browsers and Node.js: Web Workers from the
//! [`ThreadPool`], timers on its timer worker, Wasmer's JavaScript engine,
//! `fetch` and the host's package caches.
use std::{sync::Arc, time::Duration};

use futures::future::BoxFuture;
use js_sys::Uint8Array;
use once_cell::sync::OnceCell;
use wasm_bindgen::JsValue;
use wasmer::Engine;
use wasmer_module_cache::ModuleCache;
use wasmer_package::{http::HttpClient, loader::PackageCache, resolver::QueryCache};
use wasmer_types::Features;
use wlk_host::{Executor, Host, LocalFuture};

use crate::{
    http_client::FetchClient, module_cache::SharedModuleCache, node_network::NodeNetwork,
    tasks::ThreadPool,
};

pub(crate) struct WorkerRuntime {
    host: Arc<WorkerHost>,
    module_cache: Arc<SharedModuleCache>,
    http_client: Arc<FetchClient>,
    query_cache: Option<Arc<dyn QueryCache>>,
    package_cache: Option<Arc<dyn PackageCache>>,
    /// Node's sockets and resolver. A browser has neither.
    host_network: Option<NodeNetwork>,
}

impl WorkerRuntime {
    pub(crate) fn new(
        pool: Arc<ThreadPool>,
        query_cache: Option<Arc<dyn QueryCache>>,
        package_cache: Option<Arc<dyn PackageCache>>,
        host_network: Option<NodeNetwork>,
    ) -> Self {
        Self {
            host: Arc::new(WorkerHost { pool }),
            module_cache: Arc::default(),
            http_client: Arc::new(FetchClient),
            query_cache,
            package_cache,
            host_network,
        }
    }
}

impl wasmer_sdk::Runtime for WorkerRuntime {
    fn host(&self) -> Arc<dyn Host> {
        self.host.clone()
    }
    fn spawn(&self, future: BoxFuture<'static, ()>) {
        // Only fails once the pool is shut down, which drops the work as a closed
        // tokio runtime would.
        let _ = self.host.pool.spawn(Box::new(move || future));
    }
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        self.host.pool.sleep(duration)
    }
    fn engine(&self, _features: &Features) -> anyhow::Result<Engine> {
        // The JavaScript engine compiles with the host's WebAssembly, which
        // decides the features; guest imports run through JSPI where supported.
        Ok(Engine::default())
    }
    fn module_cache(&self) -> Arc<dyn ModuleCache> {
        self.module_cache.clone()
    }
    fn http_client(&self) -> Arc<dyn HttpClient + Send + Sync> {
        self.http_client.clone()
    }
    fn package_cache(&self) -> Option<Arc<dyn PackageCache>> {
        self.package_cache.clone()
    }
    fn query_cache(&self) -> Option<Arc<dyn QueryCache>> {
        self.query_cache.clone()
    }
    fn open_host_network(
        &self,
        closed: BoxFuture<'static, ()>,
    ) -> Option<Arc<dyn wlk_vnet::Backend>> {
        match &self.host_network {
            Some(network) => Some(network.open(closed)),
            None => crate::wisp::open(&self.host.pool, closed),
        }
    }
}

/// Clocks and entropy from the JavaScript global, and the pool as executor.
struct WorkerHost {
    pool: Arc<ThreadPool>,
}

impl Host for WorkerHost {
    fn realtime(&self) -> Duration {
        Duration::from_secs_f64(js_sys::Date::now() / 1000.0)
    }
    fn monotonic(&self) -> Duration {
        // `performance.now()` counts from each worker's own start, so add its
        // `timeOrigin` and measure from the first reading of any worker. Every
        // worker then reads one clock.
        static ORIGIN: OnceCell<f64> = OnceCell::new();
        let now = high_resolution_now();
        let origin = *ORIGIN.get_or_init(|| now);
        Duration::from_secs_f64((now - origin).max(0.0) / 1000.0)
    }
    fn sleep(&self, duration: Duration) -> LocalFuture<'_, ()> {
        self.pool.sleep(duration)
    }
    fn random(&self, buf: &mut [u8]) {
        fill_random(buf);
    }
    fn executor(&self) -> &dyn Executor {
        &*self.pool
    }
    fn report(&self, message: &str) {
        web_sys::console::error_1(&JsValue::from_str(message));
    }
}

/// `performance.timeOrigin + performance.now()`, in milliseconds since the epoch.
pub(crate) fn high_resolution_now() -> f64 {
    // The host's clock, not the global's (see `crate::host_globals`).
    let performance = crate::host_globals::performance();
    performance.map_or_else(js_sys::Date::now, |performance| {
        performance.time_origin() + performance.now()
    })
}

/// `crypto.getRandomValues` refuses views of shared memory and fills at most
/// 64 KiB per call, so fill a private buffer chunk by chunk.
fn fill_random(buf: &mut [u8]) {
    const CHUNK: usize = 65_536;
    // The host's crypto, not the global's (see `crate::host_globals`).
    let crypto =
        crate::host_globals::crypto().expect("the JavaScript host has no `crypto.getRandomValues`");
    for chunk in buf.chunks_mut(CHUNK) {
        let scratch = Uint8Array::new_with_length(chunk.len() as u32);
        crypto
            .get_random_values_with_array_buffer_view(&scratch)
            .expect("crypto.getRandomValues failed");
        scratch.copy_to(chunk);
    }
}
