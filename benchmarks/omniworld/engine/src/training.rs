//! Collect one batch inside the owning thread's existing guest and store.
use super::{
    ACT_DIM, ActorCriticNet, ContextTracker, CounterfactualNode, PooledPythonWorld,
    PythonWorldSnapshot, Rng64, ThreadWorldPool, TrajStep, WorkerBatchOut, env_boot, env_step,
    finalize_episode_gae,
};

pub(super) struct Rollout {
    pub(super) run_seed: u64,
    pub(super) tid: usize,
    pub(super) branched_mode: bool,
    pub(super) steps_per_worker: usize,
}

impl Rollout {
    pub(super) fn collect(
        &self,
        pool: &mut ThreadWorldPool,
        world: &mut PooledPythonWorld,
        bsnap: &PythonWorldSnapshot,
        local_net: &ActorCriticNet,
        chk_idx: usize,
        shift_active: bool,
    ) -> WorkerBatchOut {
        let Self {
            run_seed,
            tid,
            branched_mode,
            steps_per_worker,
        } = *self;
        // In the fixture, record every real or speculative action before the
        // guest executes it. Keep both allocation and recording out of release runs.
        #[cfg(test)]
        let mut all_actions = Vec::new();
        #[cfg(test)]
        let mut env_step =
            |pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld, action: usize| {
                assert!(action < ACT_DIM);
                all_actions.push(u8::try_from(action).unwrap());
                env_step(pool, world, action)
            };
        let mut rng = Rng64::new(
            run_seed
                .wrapping_mul(1_000_003)
                .wrapping_add((chk_idx as u64) * 977)
                .wrapping_add(tid as u64),
        );

        let mut samples = Vec::new();
        let mut cf_nodes = Vec::new();
        let mut steps_used = 0usize;
        let mut eps_done = 0usize;
        let mut rewinds_used = 0usize;
        let mut local_ep = 0u64;

        while steps_used < steps_per_worker {
            let ep_seed =
                run_seed * 1_000_000 + (chk_idx as u64) * 10_000 + (tid as u64) * 500 + local_ep;
            local_ep += 1;

            let (mut crisis, mut obs) = env_boot(pool, world, bsnap, ep_seed, shift_active, 40);
            rewinds_used += 1;
            let mut ctx = ContextTracker::from_initial_obs(&obs);
            let mut traj: Vec<TrajStep> = Vec::with_capacity(40);
            let mut crises_branched = 0usize;
            let mut last_branch_turn = 0usize;

            for turn in 0..40 {
                if steps_used >= steps_per_worker + 24 {
                    break;
                }
                let x = ctx.build_input(&obs);
                let fc = local_net.forward(&x);

                if branched_mode
                    && crisis
                    && crises_branched < 3
                    && (turn == 0 || turn >= last_branch_turn + 5)
                    && steps_used + 25 <= steps_per_worker + 28
                {
                    crises_branched += 1;
                    last_branch_turn = turn;
                    let snap_c = pool.snapshot(world);
                    let mut q_vals = [0.0; ACT_DIM];

                    for (cand_a, candidate) in q_vals.iter_mut().enumerate() {
                        pool.rewind(world, &snap_c);
                        rewinds_used += 1;
                        let mut branch_ctx = ctx;
                        let mut branch_rng =
                            Rng64::new(ep_seed ^ ((turn as u64) << 8) ^ (cand_a as u64));

                        // Step 1: candidate counterfactual action `cand_a`
                        let st1 = env_step(pool, world, cand_a);
                        steps_used += 1;
                        let mut q = st1.reward;
                        if !st1.done {
                            branch_ctx.observe(&st1.obs);
                            // Steps 2..3: 2 lookahead policy rollouts + critic bootstrap
                            let mut cur_obs = st1.obs;
                            let mut disc = 0.97;
                            let mut ended = false;
                            for _h in 1..3 {
                                let xh = branch_ctx.build_input(&cur_obs);
                                let fch = local_net.forward(&xh);
                                let (ah, _) = local_net.sample_action(&fch.probs, &mut branch_rng);
                                let sth = env_step(pool, world, ah);
                                steps_used += 1;
                                q += disc * sth.reward;
                                disc *= 0.97;
                                branch_ctx.observe(&sth.obs);
                                cur_obs = sth.obs;
                                if sth.done {
                                    ended = true;
                                    break;
                                }
                            }
                            if !ended {
                                let xb = branch_ctx.build_input(&cur_obs);
                                q += disc * local_net.forward(&xb).value;
                            }
                        }
                        *candidate = q;
                    }

                    cf_nodes.push(CounterfactualNode { x, q_vals });

                    // Rewind back to crisis checkpoint and advance along best survivor future!
                    pool.rewind(world, &snap_c);
                    rewinds_used += 1;
                    let mut best_a = 0;
                    for a in 1..ACT_DIM {
                        if q_vals[a] > q_vals[best_a] {
                            best_a = a;
                        }
                    }
                    let st = env_step(pool, world, best_a);
                    steps_used += 1;
                    traj.push(TrajStep {
                        x,
                        act: best_a,
                        old_logp: fc.probs[best_a].ln(),
                        reward: st.reward,
                        value: fc.value,
                        done: st.done,
                    });
                    crisis = st.crisis;
                    obs = st.obs;
                    ctx.observe(&obs);
                    if st.done {
                        eps_done += 1;
                        break;
                    }
                } else {
                    let (act, logp) = local_net.sample_action(&fc.probs, &mut rng);
                    let st = env_step(pool, world, act);
                    steps_used += 1;
                    traj.push(TrajStep {
                        x,
                        act,
                        old_logp: logp,
                        reward: st.reward,
                        value: fc.value,
                        done: st.done,
                    });
                    crisis = st.crisis;
                    obs = st.obs;
                    ctx.observe(&obs);
                    if st.done {
                        eps_done += 1;
                        break;
                    }
                }
            }

            if !traj.is_empty() {
                let boot_v = if traj.last().unwrap().done {
                    0.0
                } else {
                    local_net.forward(&ctx.build_input(&obs)).value
                };
                samples.extend(finalize_episode_gae(&traj, boot_v));
            }
        }

        WorkerBatchOut {
            samples,
            cf_nodes,
            env_steps: steps_used,
            episodes: eps_done.max(1),
            rewinds: rewinds_used,
            #[cfg(test)]
            all_actions,
        }
    }
}

#[cfg(test)]
mod tests;
