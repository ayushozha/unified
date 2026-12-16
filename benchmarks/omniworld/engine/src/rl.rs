// Deterministic 6,345-parameter Context-Augmented Neural Actor-Critic (`24 -> 64 -> 64 -> 8 + 1`)
// Supports both Standard Flat PPO (`Config B`) and Counterfactual Branched & Rewind Tree-GRPO (`Config D`).
// Uses identical SplitMix64 initialization and matrix math as `competitors_bench.py` (`Configs A & C`).

pub const IN_DIM: usize = 24; // 16 live obs + 8 exponential moving trend deltas
pub const HID_DIM: usize = 64;
pub const ACT_DIM: usize = 8;

const O_W1: usize = 0;
const O_B1: usize = O_W1 + HID_DIM * IN_DIM; // 1536
const O_W2: usize = O_B1 + HID_DIM; // 1600
const O_B2: usize = O_W2 + HID_DIM * HID_DIM; // 5696
const O_WPI: usize = O_B2 + HID_DIM; // 5760
const O_BPI: usize = O_WPI + ACT_DIM * HID_DIM; // 6272
const O_WV: usize = O_BPI + ACT_DIM; // 6280
const O_BV: usize = O_WV + HID_DIM; // 6344
pub const TOTAL_PARAMS: usize = O_BV + 1; // 6345

pub const CTX_INDICES: [usize; 8] = [0, 1, 2, 5, 7, 10, 12, 14];

#[derive(Clone, Copy)]
pub struct Rng64(pub u64);

impl Rng64 {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    #[inline]
    pub fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
    #[inline]
    pub fn uniform(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_f64()
    }
}

#[derive(Clone, Copy)]
pub struct ContextTracker {
    pub ema: [f64; 8],
}

impl ContextTracker {
    pub fn from_initial_obs(obs: &[f64; 16]) -> Self {
        let mut ema = [0.0; 8];
        for (k, &idx) in CTX_INDICES.iter().enumerate() {
            ema[k] = obs[idx];
        }
        Self { ema }
    }

    pub fn build_input(&self, obs: &[f64; 16]) -> [f64; IN_DIM] {
        let mut x = [0.0; IN_DIM];
        x[..16].copy_from_slice(obs);
        for (k, &idx) in CTX_INDICES.iter().enumerate() {
            x[16 + k] = (obs[idx] - self.ema[k]) * 2.0;
        }
        x
    }

    pub fn observe(&mut self, obs: &[f64; 16]) {
        for (k, &idx) in CTX_INDICES.iter().enumerate() {
            self.ema[k] = 0.65 * self.ema[k] + 0.35 * obs[idx];
        }
    }
}

#[derive(Clone)]
pub struct ForwardCache {
    pub h1: [f64; HID_DIM],
    pub h2: [f64; HID_DIM],
    pub probs: [f64; ACT_DIM],
    pub value: f64,
}

#[derive(Clone)]
pub struct ActorCriticNet {
    pub params: Vec<f64>,
    pub m: Vec<f64>,
    pub v: Vec<f64>,
    pub step_t: u64,
}

impl ActorCriticNet {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng64::new(seed);
        let mut params = vec![0.0; TOTAL_PARAMS];
        let s1 = (6.0 / ((IN_DIM + HID_DIM) as f64)).sqrt();
        for p in &mut params[O_W1..O_B1] {
            *p = rng.uniform(-s1, s1);
        }
        let s2 = (6.0 / ((HID_DIM + HID_DIM) as f64)).sqrt();
        for p in &mut params[O_W2..O_B2] {
            *p = rng.uniform(-s2, s2);
        }
        let spi = 0.08;
        for p in &mut params[O_WPI..O_BPI] {
            *p = rng.uniform(-spi, spi);
        }
        let sv = (6.0 / ((HID_DIM + 1) as f64)).sqrt() * 0.5;
        for p in &mut params[O_WV..O_BV] {
            *p = rng.uniform(-sv, sv);
        }
        Self {
            params,
            m: vec![0.0; TOTAL_PARAMS],
            v: vec![0.0; TOTAL_PARAMS],
            step_t: 0,
        }
    }

    pub fn forward(&self, x: &[f64; IN_DIM]) -> ForwardCache {
        let p = &self.params;
        let mut h1 = [0.0; HID_DIM];
        for i in 0..HID_DIM {
            let mut sum = p[O_B1 + i];
            let row = O_W1 + i * IN_DIM;
            for j in 0..IN_DIM {
                sum += p[row + j] * x[j];
            }
            h1[i] = sum.tanh();
        }
        let mut h2 = [0.0; HID_DIM];
        for i in 0..HID_DIM {
            let mut sum = p[O_B2 + i];
            let row = O_W2 + i * HID_DIM;
            for j in 0..HID_DIM {
                sum += p[row + j] * h1[j];
            }
            h2[i] = sum.tanh();
        }
        let mut logits = [0.0; ACT_DIM];
        let mut max_l = f64::NEG_INFINITY;
        for a in 0..ACT_DIM {
            let mut sum = p[O_BPI + a];
            let row = O_WPI + a * HID_DIM;
            for j in 0..HID_DIM {
                sum += p[row + j] * h2[j];
            }
            logits[a] = sum;
            if sum > max_l {
                max_l = sum;
            }
        }
        let mut probs = [0.0; ACT_DIM];
        let mut denom = 0.0;
        for a in 0..ACT_DIM {
            let e = (logits[a] - max_l).exp();
            probs[a] = e;
            denom += e;
        }
        for prob in &mut probs {
            *prob = (*prob / denom).max(1e-12);
        }
        let mut val = p[O_BV];
        for j in 0..HID_DIM {
            val += p[O_WV + j] * h2[j];
        }
        ForwardCache {
            h1,
            h2,
            probs,
            value: val,
        }
    }

    pub fn sample_action(&self, probs: &[f64; ACT_DIM], rng: &mut Rng64) -> (usize, f64) {
        let u = rng.next_f64();
        let mut cdf = 0.0;
        let mut chosen = ACT_DIM - 1;
        for (a, &pr) in probs.iter().enumerate() {
            cdf += pr;
            if u <= cdf {
                chosen = a;
                break;
            }
        }
        (chosen, probs[chosen].ln())
    }

    pub fn greedy_action(probs: &[f64; ACT_DIM]) -> usize {
        let mut best_a = 0;
        let mut best_p = probs[0];
        for (a, &pr) in probs.iter().enumerate().skip(1) {
            if pr > best_p {
                best_p = pr;
                best_a = a;
            }
        }
        best_a
    }

    fn backprop_step(
        &self,
        x: &[f64; IN_DIM],
        fc: &ForwardCache,
        d_logits: &[f64; ACT_DIM],
        d_val: f64,
        grads: &mut [f64],
    ) {
        let p = &self.params;
        let mut d_h2 = [0.0; HID_DIM];
        grads[O_BV] += d_val;
        for j in 0..HID_DIM {
            grads[O_WV + j] += d_val * fc.h2[j];
            d_h2[j] += d_val * p[O_WV + j];
        }
        for a in 0..ACT_DIM {
            let dl = d_logits[a];
            if dl == 0.0 {
                continue;
            }
            grads[O_BPI + a] += dl;
            let row = O_WPI + a * HID_DIM;
            for j in 0..HID_DIM {
                grads[row + j] += dl * fc.h2[j];
                d_h2[j] += dl * p[row + j];
            }
        }
        let mut d_h1 = [0.0; HID_DIM];
        for i in 0..HID_DIM {
            let dz2 = d_h2[i] * (1.0 - fc.h2[i] * fc.h2[i]);
            grads[O_B2 + i] += dz2;
            let row = O_W2 + i * HID_DIM;
            for j in 0..HID_DIM {
                grads[row + j] += dz2 * fc.h1[j];
                d_h1[j] += dz2 * p[row + j];
            }
        }
        for i in 0..HID_DIM {
            let dz1 = d_h1[i] * (1.0 - fc.h1[i] * fc.h1[i]);
            grads[O_B1 + i] += dz1;
            let row = O_W1 + i * IN_DIM;
            for j in 0..IN_DIM {
                grads[row + j] += dz1 * x[j];
            }
        }
    }

    pub fn adam_apply(&mut self, grads: &mut [f64], lr: f64) {
        let mut norm_sq = 0.0;
        for g in grads.iter() {
            norm_sq += g * g;
        }
        let norm = norm_sq.sqrt();
        if norm > 1.0 {
            let scale = 1.0 / norm;
            for g in grads.iter_mut() {
                *g *= scale;
            }
        }
        self.step_t += 1;
        let beta1: f64 = 0.9;
        let beta2: f64 = 0.999;
        let bc1 = 1.0 - beta1.powi(self.step_t as i32);
        let bc2 = 1.0 - beta2.powi(self.step_t as i32);
        for i in 0..TOTAL_PARAMS {
            let g = grads[i];
            self.m[i] = beta1 * self.m[i] + (1.0 - beta1) * g;
            self.v[i] = beta2 * self.v[i] + (1.0 - beta2) * g * g;
            let m_hat = self.m[i] / bc1;
            let v_hat = self.v[i] / bc2;
            self.params[i] -= lr * m_hat / (v_hat.sqrt() + 1e-8);
        }
    }

    pub fn update_ppo_and_tree_grpo(
        &mut self,
        samples: &[PpoSample],
        cf_nodes: &[CounterfactualNode],
        lr: f64,
    ) {
        if samples.is_empty() && cf_nodes.is_empty() {
            return;
        }
        let mut mean_adv = 0.0;
        if !samples.is_empty() {
            for s in samples {
                mean_adv += s.adv;
            }
            mean_adv /= samples.len() as f64;
        }
        let mut var_adv = 0.0;
        if !samples.is_empty() {
            for s in samples {
                let d = s.adv - mean_adv;
                var_adv += d * d;
            }
            var_adv /= samples.len() as f64;
        }
        let std_adv = var_adv.sqrt() + 1e-6;

        let clip_eps = 0.20;
        let ent_coef = 0.015;
        let val_coef = 0.50;
        let cf_coef = 1.35;
        let tau = 0.40;

        // 3 PPO + Counterfactual Tree-GRPO optimization epochs per checkpoint
        for _epoch in 0..3 {
            let mut grads = vec![0.0; TOTAL_PARAMS];
            if !samples.is_empty() {
                let inv_n = 1.0 / (samples.len() as f64);
                for s in samples {
                    let fc = self.forward(&s.x);
                    let adv = (s.adv - mean_adv) / std_adv;
                    let logp = fc.probs[s.act].ln();
                    let ratio = (logp - s.old_logp).exp();
                    let unclipped = (adv >= 0.0 && ratio < 1.0 + clip_eps)
                        || (adv < 0.0 && ratio > 1.0 - clip_eps);

                    let mut ent = 0.0;
                    for &pr in &fc.probs {
                        ent -= pr * pr.ln();
                    }
                    let mut d_logits = [0.0; ACT_DIM];
                    for a in 0..ACT_DIM {
                        let pr = fc.probs[a];
                        let ind = if a == s.act { 1.0 } else { 0.0 };
                        let g_surr = if unclipped {
                            ratio * adv * (pr - ind)
                        } else {
                            0.0
                        };
                        let g_ent = ent_coef * pr * (pr.ln() + ent);
                        d_logits[a] = (g_surr + g_ent) * inv_n;
                    }
                    let d_val = val_coef * (fc.value - s.ret) * inv_n;
                    self.backprop_step(&s.x, &fc, &d_logits, d_val, &mut grads);
                }
            }

            if !cf_nodes.is_empty() {
                let inv_cf = 1.0 / (cf_nodes.len() as f64);
                for node in cf_nodes {
                    let fc = self.forward(&node.x);
                    let mut q_mean = 0.0;
                    for &q in &node.q_vals {
                        q_mean += q;
                    }
                    q_mean /= ACT_DIM as f64;
                    let mut q_var = 0.0;
                    for &q in &node.q_vals {
                        let d = q - q_mean;
                        q_var += d * d;
                    }
                    let q_std = (q_var / (ACT_DIM as f64)).sqrt() + 1e-5;

                    let mut scaled = [0.0; ACT_DIM];
                    let mut max_s = f64::NEG_INFINITY;
                    for a in 0..ACT_DIM {
                        let sc = ((node.q_vals[a] - q_mean) / q_std) / tau;
                        scaled[a] = sc;
                        if sc > max_s {
                            max_s = sc;
                        }
                    }
                    let mut p_star = [0.0; ACT_DIM];
                    let mut sum_e = 0.0;
                    for a in 0..ACT_DIM {
                        let e = (scaled[a] - max_s).exp();
                        p_star[a] = e;
                        sum_e += e;
                    }
                    let mut v_star = 0.0;
                    for a in 0..ACT_DIM {
                        p_star[a] /= sum_e;
                        v_star += p_star[a] * node.q_vals[a];
                    }

                    let mut d_logits = [0.0; ACT_DIM];
                    for a in 0..ACT_DIM {
                        d_logits[a] = cf_coef * (fc.probs[a] - p_star[a]) * inv_cf;
                    }
                    let d_val = val_coef * (fc.value - v_star) * inv_cf;
                    self.backprop_step(&node.x, &fc, &d_logits, d_val, &mut grads);
                }
            }

            self.adam_apply(&mut grads, lr);
        }
    }
}

#[derive(Clone)]
pub struct TrajStep {
    pub x: [f64; IN_DIM],
    pub act: usize,
    pub old_logp: f64,
    pub reward: f64,
    pub value: f64,
    pub done: bool,
}

#[derive(Clone)]
pub struct PpoSample {
    pub x: [f64; IN_DIM],
    pub act: usize,
    pub old_logp: f64,
    pub adv: f64,
    pub ret: f64,
}

#[derive(Clone)]
pub struct CounterfactualNode {
    pub x: [f64; IN_DIM],
    pub q_vals: [f64; ACT_DIM],
}

pub fn finalize_episode_gae(traj: &[TrajStep], bootstrap_val: f64) -> Vec<PpoSample> {
    let gamma = 0.97;
    let lam = 0.92;
    let n = traj.len();
    let mut out = vec![
        PpoSample {
            x: [0.0; IN_DIM],
            act: 0,
            old_logp: 0.0,
            adv: 0.0,
            ret: 0.0,
        };
        n
    ];
    let mut gae = 0.0;
    for t in (0..n).rev() {
        let next_v = if traj[t].done {
            0.0
        } else if t + 1 < n {
            traj[t + 1].value
        } else {
            bootstrap_val
        };
        let mask = if traj[t].done { 0.0 } else { 1.0 };
        let delta = traj[t].reward + gamma * next_v * mask - traj[t].value;
        gae = delta + gamma * lam * mask * gae;
        out[t] = PpoSample {
            x: traj[t].x,
            act: traj[t].act,
            old_logp: traj[t].old_logp,
            adv: gae,
            ret: gae + traj[t].value,
        };
    }
    out
}
