//! Schedule only unstarted episode indices. A Store never leaves its creating thread.
use super::{
    ActorCriticNet, ContextTracker, EvalShiftMode, EvalSummary, PooledPythonWorld,
    PythonWorldSnapshot, ThreadWorldPool, env_boot, env_step,
};
use crossbeam_deque::{Steal, Stealer, Worker};
use std::thread;

const WORKERS: usize = 16;

fn steal(id: usize, peers: &[Stealer<usize>]) -> Option<usize> {
    loop {
        let mut retry = false;
        for offset in 1..peers.len() {
            match peers[(id + offset) % peers.len()].steal() {
                Steal::Success(job) => return Some(job),
                Steal::Retry => retry = true,
                Steal::Empty => {}
            }
        }
        if !retry {
            return None;
        }
    }
}

// The queues are fully populated before starting the workers. No child
// jobs are ever added, so an empty scan is sufficient for termination.
fn distribute<S, T: Send>(
    count: usize,
    width: usize,
    balance: bool,
    init: impl Fn(usize) -> S + Sync,
    run: impl Fn(&mut S, usize) -> T + Sync,
) -> Vec<T> {
    let width = width.clamp(1, count.max(1));
    let locals: Vec<_> = (0..count)
        .step_by(width)
        .map(|start| {
            let local = Worker::new_lifo();
            for index in (start..count.min(start.saturating_add(width))).rev() {
                local.push(index);
            }
            local
        })
        .collect();
    let peers: Vec<_> = locals.iter().map(Worker::stealer).collect();
    let mut results = Vec::with_capacity(count);
    thread::scope(|scope| {
        let mut threads = Vec::with_capacity(locals.len());
        for (id, local) in locals.into_iter().enumerate() {
            let (init, run, peers) = (&init, &run, &peers);
            threads.push(scope.spawn(move || {
                let mut output = Vec::with_capacity(width);
                let mut state = init(id);
                while let Some(index) = local
                    .pop()
                    .or_else(|| if balance { steal(id, peers) } else { None })
                {
                    output.push((index, run(&mut state, index)));
                }
                output
            }));
        }
        for handle in threads {
            match handle.join() {
                Ok(items) => results.extend(items),
                Err(error) => std::panic::resume_unwind(error),
            }
        }
    });
    results.sort_unstable_by_key(|(id, _)| *id);
    results.into_iter().map(|(_, out)| out).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Outcome {
    reward: f64,
    equity: f64,
    survived: bool,
}

pub(super) struct Policy<'a> {
    pub net: &'a ActorCriticNet,
    pub engine: &'a wasmer_engine::Engine,
    pub module: &'a wasmer_engine::Module,
    pub base: &'a PythonWorldSnapshot,
    pub shift: EvalShiftMode,
    pub horizon: usize,
    pub guard: bool,
}

impl Policy<'_> {
    fn worker(&self) -> (ThreadWorldPool, PooledPythonWorld) {
        let mut pool = ThreadWorldPool::new(self.engine, self.module);
        let world = pool.fork_world(self.base, 0);
        (pool, world)
    }

    fn episode(
        &self,
        (pool, world): &mut (ThreadWorldPool, PooledPythonWorld),
        wseed: u64,
    ) -> Outcome {
        let net = self.net;
        let horizon = self.horizon;
        let shift = match self.shift {
            EvalShiftMode::Fixed(f) => f,
            EvalShiftMode::MixedOod => (wseed % 2) == 1,
        };
        let (mut crisis, mut obs) = env_boot(pool, world, self.base, wseed, shift, horizon);
        let mut ctx = ContextTracker::from_initial_obs(&obs);
        let mut ep_r = 0.0;
        let mut last_eq = 380.0;
        let mut bk = false;

        for _t in 0..horizon {
            let x = ctx.build_input(&obs);
            let fc = net.forward(&x);
            let chosen_act = if self.guard && crisis {
                // Evaluate the four highest probabilities up to two turns ahead.
                let mut ranked: Vec<(usize, f64)> = fc.probs.iter().copied().enumerate().collect();
                ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
                let snap_c = pool.snapshot(world);
                let mut best_a = ranked[0].0;
                let mut best_q = f64::NEG_INFINITY;
                for &(cand_a, _) in ranked.iter().take(4) {
                    pool.rewind(world, &snap_c);
                    let mut ctx_c = ctx;
                    let st1 = env_step(pool, world, cand_a);
                    let mut q = st1.reward;
                    if !st1.done {
                        ctx_c.observe(&st1.obs);
                        let x2 = ctx_c.build_input(&st1.obs);
                        let fc2 = net.forward(&x2);
                        let a2 = ActorCriticNet::greedy_action(&fc2.probs);
                        let st2 = env_step(pool, world, a2);
                        q += 0.97 * st2.reward;
                        if !st2.done {
                            ctx_c.observe(&st2.obs);
                            q += 0.97 * 0.97 * net.forward(&ctx_c.build_input(&st2.obs)).value;
                        }
                    }
                    if q > best_q {
                        best_q = q;
                        best_a = cand_a;
                    }
                }
                pool.rewind(world, &snap_c);
                best_a
            } else {
                ActorCriticNet::greedy_action(&fc.probs)
            };

            let st = env_step(pool, world, chosen_act);
            ep_r += st.reward;
            last_eq = st.equity;
            bk = st.bankrupt;
            crisis = st.crisis;
            obs = st.obs;
            ctx.observe(&obs);
            if st.done {
                break;
            }
        }
        Outcome {
            reward: ep_r,
            equity: last_eq,
            survived: !bk,
        }
    }

    pub(super) fn evaluate(&self, seeds: &[u64]) -> EvalSummary {
        let width = seeds.len().div_ceil(WORKERS).max(1);
        let results = distribute(
            seeds.len(),
            width,
            true,
            |_| self.worker(),
            |state, i| self.episode(state, seeds[i]),
        );
        reduce(&results, width)
    }
}

// Keep the original chunk boundaries and addition order. Completion order
// must not change even the last bit of a reported floating-point result.
fn reduce(results: &[Outcome], width: usize) -> EvalSummary {
    let mut reward = 0.0;
    let mut equity = 0.0;
    let mut survived = 0;
    for chunk in results.chunks(width) {
        let mut sums = (0., 0.);
        for item in chunk {
            sums.0 += item.reward;
            sums.1 += item.equity;
            survived += usize::from(item.survived);
        }
        reward += sums.0;
        equity += sums.1;
    }
    // The two internal evaluation splits have fixed nonempty seed ranges.
    assert!(!results.is_empty(), "no episodes to summarize");
    let n = results.len() as f64;
    EvalSummary {
        mean_reward: reward / n,
        mean_equity: equity / n,
        survival_rate: survived as f64 / n,
    }
}

#[cfg(test)]
mod tests;
