//! Grade public data in a second Store. The agent never mounts private code.
use crate::{PooledPythonWorld, ThreadWorldPool, py_vm::MultiInstanceWorldSnapshot};
use serde_json::Value;

pub(crate) fn read_terminal(
    pool: &mut ThreadWorldPool,
    frozen: &MultiInstanceWorldSnapshot,
) -> Result<Value, String> {
    let mut view = pool.fork_multi_instance_world(frozen, 0);
    let inspect = concat!(
        include_str!("../../../chronolab_inspect.py"),
        "\ndef export_public(_): return collect_report(episode)\n"
    );
    let result = (|| {
        let (code, _) = pool
            .try_exec_python(&mut view, inspect)
            .map_err(|e| e.to_string())?;
        if code != 0 {
            return Err("could not open read-only evidence".into());
        }
        let mut data = [0_u8; crate::py_vm::CMD_BUF_CAP];
        let n = pool
            .call_bytes(&mut view, c"export_public", &[], &mut data)
            .map_err(|e| e.to_string())?;
        serde_json::from_slice(&data[..n]).map_err(|e| e.to_string())
    })();
    drop(view);
    pool.store.reclaim();
    result
}

pub(crate) struct Vault {
    pool: ThreadWorldPool,
    world: PooledPythonWorld,
    clean: MultiInstanceWorldSnapshot,
}

impl Vault {
    pub(crate) fn new(cache: Option<&std::path::Path>) -> Result<Self, String> {
        let (mut pool, mut world) = crate::world_fixture::service_world(cache);
        let bootstrap = concat!(
            "import sys\nsys.path.insert(0,'/testing')\n",
            include_str!("../../../chronolab_verifier.py"),
            "\nfrom guest_pytest import run_suite\n"
        );
        let (code, reason) = pool
            .try_exec_python(&mut world, bootstrap)
            .map_err(|e| e.to_string())?;
        if code != 0 {
            return Err(format!("private interpreter bootstrap failed: {reason}"));
        }
        let clean = pool.snapshot_multi_instance(&world);
        Ok(Self { pool, world, clean })
    }

    fn check(
        pool: &mut ThreadWorldPool,
        world: &mut PooledPythonWorld,
        input: &[u8],
    ) -> Result<Value, String> {
        let mut output = [0_u8; 1024];
        let n = pool
            .call_bytes(world, c"evaluate", input, &mut output)
            .map_err(|e| e.to_string())?;
        serde_json::from_slice(&output[..n]).map_err(|e| e.to_string())
    }

    pub(crate) fn score(
        &mut self,
        worker: &mut ThreadWorldPool,
        frozen: &MultiInstanceWorldSnapshot,
        settings: &Value,
    ) -> Result<Value, String> {
        let report = read_terminal(worker, frozen)?;
        let input = serde_json::to_vec(&(settings, report)).map_err(|e| e.to_string())?;
        self.pool
            .rewind_multi_instance(&mut self.world, &self.clean);
        Self::check(&mut self.pool, &mut self.world, &input)
    }

    #[cfg(test)]
    pub(crate) fn clean(&self) -> &MultiInstanceWorldSnapshot {
        &self.clean
    }

    #[cfg(test)]
    pub(crate) fn fresh_score(
        &mut self,
        worker: &mut ThreadWorldPool,
        frozen: &MultiInstanceWorldSnapshot,
        settings: &Value,
    ) -> Result<Value, String> {
        let report = read_terminal(worker, frozen)?;
        let input = serde_json::to_vec(&(settings, report)).map_err(|e| e.to_string())?;
        let mut fresh = self.pool.fork_multi_instance_world(&self.clean, 0);
        let result = Vault::check(&mut self.pool, &mut fresh, &input)?;
        drop(fresh);
        self.pool.store.reclaim();
        Ok(result)
    }
}
