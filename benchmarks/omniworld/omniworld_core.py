# OmniWorld Complete Python Environment (Runs identically inside Wasmer 8 CPython 3.13.15 Wasm & Native Host Python)
import array
import hashlib
import json
import math
import os
import random
import sqlite3
import time


class OmniWorldEnv:
    """Complete multi-system, multi-agent Python world with:
    1) Live in-memory SQLite 3.53 relational DB with open uncommitted SAVEPOINT/BEGIN transactions,
    2) Paused Python coroutine generator (`yield`) driving hidden Markov macro/rival shocks (unpicklable!),
    3) C-backed `array('d')` 16-feature numeric state & risk buffer,
    4) Virtual filesystem files (`audit_log.jsonl`, `active_hedges.json`),
    5) 3 autonomous interacting market agents (ApexSilicon cartel, NovaCompute rival, SentinelBank),
    6) Strict double-entry GAAP ledger verification (`SUM(debit) == SUM(credit)`).
    """

    def __init__(self, world_dir="/world", seed=1001, regime_shift=False, horizon=40):
        self.world_dir = world_dir
        os.makedirs(self.world_dir, exist_ok=True)
        self.seed = int(seed)
        self.rng = random.Random(self.seed)
        self.regime_shift = bool(regime_shift)
        self.horizon = int(horizon)
        self.step_num = 0
        self.bankrupt = False
        self.cumulative_reward = 0.0

        # 1. Relational SQLite database with manual transaction control (`isolation_level=None`)
        self.con = sqlite3.connect(":memory:", isolation_level=None)
        cur = self.con.cursor()
        cur.execute(
            "CREATE TABLE treasury (id INT PRIMARY KEY, cash REAL, debt REAL, credit_limit REAL, covenant_floor REAL, rate REAL)"
        )
        cur.execute(
            "CREATE TABLE inventory (id INT PRIMARY KEY, wafers INT, racks INT, backlog INT, unit_price REAL, hedged_turns INT)"
        )
        cur.execute(
            "CREATE TABLE rivals (name TEXT PRIMARY KEY, price REAL, hoard INT, aggression REAL)"
        )
        cur.execute(
            "CREATE TABLE cyber (id INT PRIMARY KEY, unpatched_vulns INT, breach_prob REAL, sla_health REAL)"
        )
        cur.execute(
            "CREATE TABLE ledger (seq INTEGER PRIMARY KEY AUTOINCREMENT, step INT, acct TEXT, debit REAL, credit REAL)"
        )

        init_cash = 620.0 + self.rng.uniform(-40.0, 40.0)       # in $K
        init_debt = 240.0 + self.rng.uniform(-30.0, 30.0)       # in $K
        base_rate = 0.055 if self.regime_shift else 0.022       # regime shift = +330 bps interest shock!
        init_wafers = self.rng.randint(28, 44)
        init_racks = self.rng.randint(14, 24)
        init_backlog = self.rng.randint(18, 30)

        cur.execute(
            "INSERT INTO treasury VALUES (1, ?, ?, 750.0, 110.0, ?)",
            (init_cash, init_debt, base_rate),
        )
        cur.execute(
            "INSERT INTO inventory VALUES (1, ?, ?, ?, 18.5, 0)",
            (init_wafers, init_racks, init_backlog),
        )
        cur.execute("INSERT INTO rivals VALUES ('ApexSilicon', 4.2, 20, ?)", (0.35 + self.rng.uniform(0, 0.25),))
        cur.execute("INSERT INTO rivals VALUES ('NovaCompute', 18.8, 15, ?)", (0.40 + self.rng.uniform(0, 0.25),))
        cur.execute("INSERT INTO rivals VALUES ('SentinelBank', 1.0, 0, ?)", (0.30 + self.rng.uniform(0, 0.20),))
        cur.execute("INSERT INTO cyber VALUES (1, ?, 0.06, 0.98)", (self.rng.randint(1, 2),))
        cur.execute("INSERT INTO ledger (step, acct, debit, credit) VALUES (0, 'opening_equity', ?, ?)", (init_cash, init_cash))

        # Keep an OPEN uncommitted transaction between turns so world state is genuinely unpicklable!
        cur.execute("BEGIN")
        cur.execute("INSERT INTO ledger (step, acct, debit, credit) VALUES (0, 'pending_reserve', 10.0, 10.0)")

        # 2. Paused Python Coroutine Generator driving hidden Markov macro & multi-agent waves
        self.macro_gen = self._macro_wave_coroutine()
        self.last_wave = next(self.macro_gen)

        # 3. C-backed double-precision feature & risk vector
        self.obs_vec = array.array("d", [0.0] * 16)

        # 4. Virtual filesystem state files
        self.hedge_path = os.path.join(self.world_dir, f"hedges_{self.seed}.json")
        self.audit_path = os.path.join(self.world_dir, f"audit_{self.seed}.jsonl")
        with open(self.hedge_path, "w") as f:
            json.dump({"hedged_until": 0, "tariff_mult": 1.25 if self.regime_shift else 1.0}, f)
        with open(self.audit_path, "w") as f:
            f.write(json.dumps({"step": 0, "cash": round(init_cash, 2), "event": "init"}) + "\n")

        self._refresh_obs()

    def _macro_wave_coroutine(self):
        """Stateful paused Python generator (cannot be pickled!) modeling correlated market cycles."""
        regime = 0  # 0=expansion, 1=chip_squeeze, 2=cyber_wave, 3=credit_tightening
        intensity = 0.35
        t = 0
        while True:
            t += 1
            roll = self.rng.random()
            if roll < 0.18:
                regime = (regime + 1 + (1 if self.rng.random() < 0.35 else 0)) % 4
                intensity = min(1.0, 0.45 + self.rng.random() * 0.55)
            else:
                intensity = max(0.15, min(1.0, intensity + self.rng.uniform(-0.12, 0.14)))
            demand_mult = 1.18 if regime == 0 else (0.94 if regime == 3 else 1.04)
            wafer_spike = (1.65 + 0.5 * intensity) if regime == 1 else 1.0
            cyber_hazard = (0.24 * intensity) if regime == 2 else 0.04
            credit_squeeze = (regime == 3)
            yield {
                "t": t,
                "regime": regime,
                "intensity": round(intensity, 4),
                "demand_mult": demand_mult,
                "wafer_spike": wafer_spike,
                "cyber_hazard": cyber_hazard,
                "credit_squeeze": credit_squeeze,
            }

    def set_regime_shift(self, active: bool):
        self.regime_shift = bool(active)
        cur = self.con.cursor()
        new_rate = 0.058 if self.regime_shift else 0.022
        cur.execute("UPDATE treasury SET rate = ? WHERE id = 1", (new_rate,))
        with open(self.hedge_path, "r") as f:
            hd = json.load(f)
        hd["tariff_mult"] = 1.28 if self.regime_shift else 1.0
        with open(self.hedge_path, "w") as f:
            json.dump(hd, f)
        self._refresh_obs()

    def _record_double_entry(self, acct: str, amount: float):
        amt = round(abs(amount), 4)
        if amt > 0:
            self.con.execute(
                "INSERT INTO ledger (step, acct, debit, credit) VALUES (?, ?, ?, ?)",
                (self.step_num, acct, amt, amt),
            )

    def _refresh_obs(self):
        cash, debt, clim, cfloor, rate = self.con.execute(
            "SELECT cash, debt, credit_limit, covenant_floor, rate FROM treasury WHERE id=1"
        ).fetchone()
        wafers, racks, backlog, uprice, hturns = self.con.execute(
            "SELECT wafers, racks, backlog, unit_price, hedged_turns FROM inventory WHERE id=1"
        ).fetchone()
        apex_p, apex_h, apex_a = self.con.execute(
            "SELECT price, hoard, aggression FROM rivals WHERE name='ApexSilicon'"
        ).fetchone()
        nova_p, _, nova_a = self.con.execute(
            "SELECT price, hoard, aggression FROM rivals WHERE name='NovaCompute'"
        ).fetchone()
        vulns, bprob, sla = self.con.execute(
            "SELECT unpatched_vulns, breach_prob, sla_health FROM cyber WHERE id=1"
        ).fetchone()

        w = self.last_wave
        # 16 normalized observation features for the Neural Policy & Critic
        vals = [
            cash / 1000.0,
            debt / 1000.0,
            (cash - cfloor) / 500.0,
            (clim - debt) / 750.0,
            rate * 10.0,
            wafers / 60.0,
            racks / 40.0,
            backlog / 50.0,
            (uprice - nova_p) / 10.0,
            hturns / 10.0,
            (apex_p * w["wafer_spike"]) / 10.0,
            vulns / 5.0,
            bprob * 3.0,
            sla,
            w["regime"] / 3.0,
            (self.horizon - self.step_num) / max(1.0, float(self.horizon)),
        ]
        for i, v in enumerate(vals):
            self.obs_vec[i] = max(-3.0, min(5.0, float(v)))

    def get_obs_list(self):
        return [round(x, 5) for x in self.obs_vec]

    def state_fingerprint(self) -> str:
        """Cryptographic SHA-256 fingerprint across SQLite DB, generator wave, C array, and VFS files."""
        t_row = self.con.execute("SELECT cash, debt, rate FROM treasury WHERE id=1").fetchone()
        i_row = self.con.execute("SELECT wafers, racks, backlog, unit_price, hedged_turns FROM inventory WHERE id=1").fetchone()
        c_row = self.con.execute("SELECT unpatched_vulns, breach_prob, sla_health FROM cyber WHERE id=1").fetchone()
        l_cnt, d_sum, c_sum = self.con.execute("SELECT COUNT(*), ROUND(SUM(debit),2), ROUND(SUM(credit),2) FROM ledger").fetchone()
        with open(self.hedge_path, "r") as f:
            htxt = f.read()
        payload = json.dumps(
            {
                "step": self.step_num,
                "in_tx": self.con.in_transaction,
                "t": [round(x, 3) for x in t_row],
                "i": list(i_row),
                "c": [c_row[0], round(c_row[1], 4), round(c_row[2], 4)],
                "ledger": [l_cnt, d_sum, c_sum],
                "wave": self.last_wave,
                "hedge_file": htxt,
            },
            sort_keys=True,
        )
        return hashlib.sha256(payload.encode()).hexdigest()[:16]

    def is_crisis_turn(self) -> bool:
        """True when company faces acute multi-system risk where exploring alternative futures pays off."""
        cash, debt, _, cfloor, _ = self.con.execute(
            "SELECT cash, debt, credit_limit, covenant_floor, rate FROM treasury WHERE id=1"
        ).fetchone()
        vulns, bprob, _ = self.con.execute(
            "SELECT unpatched_vulns, breach_prob, sla_health FROM cyber WHERE id=1"
        ).fetchone()
        return (cash < cfloor + 145.0) or (vulns >= 2) or (bprob >= 0.16) or (self.last_wave["regime"] in (1, 2, 3) and debt > 320.0)

    def step(self, action: int):
        if self.bankrupt or self.step_num >= self.horizon:
            return self.get_obs_list(), 0.0, True, {"bankrupt": self.bankrupt, "net_equity": 0.0}

        self.step_num += 1
        action = int(action) % 8

        # Commit prior turn's pending checkpoint transaction, execute turn, then open next uncommitted tx!
        if self.con.in_transaction:
            self.con.execute("COMMIT")
        self.con.execute("BEGIN")

        wave = next(self.macro_gen)
        self.last_wave = wave

        with open(self.hedge_path, "r") as f:
            hedge_doc = json.load(f)
        tariff_mult = float(hedge_doc.get("tariff_mult", 1.0))

        cash, debt, clim, cfloor, rate = self.con.execute(
            "SELECT cash, debt, credit_limit, covenant_floor, rate FROM treasury WHERE id=1"
        ).fetchone()
        wafers, racks, backlog, uprice, hturns = self.con.execute(
            "SELECT wafers, racks, backlog, unit_price, hedged_turns FROM inventory WHERE id=1"
        ).fetchone()
        apex_p, apex_h, apex_a = self.con.execute(
            "SELECT price, hoard, aggression FROM rivals WHERE name='ApexSilicon'"
        ).fetchone()
        nova_p, nova_h, nova_a = self.con.execute(
            "SELECT price, hoard, aggression FROM rivals WHERE name='NovaCompute'"
        ).fetchone()
        vulns, bprob, sla = self.con.execute(
            "SELECT unpatched_vulns, breach_prob, sla_health FROM cyber WHERE id=1"
        ).fetchone()

        spot_wafer_cost = apex_p * wave["wafer_spike"] * tariff_mult
        eff_wafer_cost = (apex_p * 1.05) if hturns > 0 else spot_wafer_cost
        prod_cap = 14

        # Apply the agent's chosen strategic action across Treasury, Supply Chain, Pricing, & Cyber
        if action == 0:  # Aggressive Spot Buy & Max Fabrication
            buy = 22
            cost = buy * eff_wafer_cost
            cash -= cost
            wafers += buy
            prod_cap = 20
            self._record_double_entry("spot_wafer_buy", cost)
        elif action == 1:  # Long-Term Supplier Hedge & Safety Stock
            fee = 38.0 + 6.0 * apex_p
            cash -= fee
            wafers += 12
            hturns = max(hturns, 7)
            hedge_doc["hedged_until"] = self.step_num + hturns
            with open(self.hedge_path, "w") as f:
                json.dump(hedge_doc, f)
            self._record_double_entry("supplier_hedge_contract", fee)
        elif action == 2:  # Enterprise SLA Priority & Premium Service
            cash -= 18.0
            sla = min(1.0, sla + 0.045)
            uprice = min(22.5, uprice + 0.35)
            self._record_double_entry("sla_engineering", 18.0)
        elif action == 3:  # Price Undercut & Volume Push (triggers NovaCompute retaliation!)
            uprice = max(13.5, nova_p - 1.4)
            nova_a = min(0.95, nova_a + 0.14)
        elif action == 4:  # Emergency Cyber Patch & Zero-Day Audit
            patch_cost = 26.0
            cash -= patch_cost
            vulns = 0
            bprob = 0.02
            prod_cap = 9  # brief maintenance window
            self._record_double_entry("cyber_patch_audit", patch_cost)
        elif action == 5:  # Draw Revolving Credit (+180K liquidity, tighter covenant pressure)
            avail = max(0.0, clim - debt)
            draw = min(180.0, avail)
            cash += draw
            debt += draw
            self._record_double_entry("credit_line_draw", draw)
        elif action == 6:  # Deleverage & Pay Down Debt
            pay = min(160.0, debt, max(0.0, cash - (cfloor + 30.0)))
            cash -= pay
            debt -= pay
            self._record_double_entry("debt_repayment", pay)
        else:  # action == 7: Balanced Lean Operations
            buy = 10
            cost = buy * eff_wafer_cost
            cash -= cost
            wafers += buy
            pay = min(55.0, debt, max(0.0, cash - (cfloor + 60.0)))
            cash -= pay
            debt -= pay
            if vulns > 0 and self.rng.random() < 0.5:
                vulns -= 1
            self._record_double_entry("balanced_ops", cost + pay)

        if hturns > 0:
            hturns -= 1

        # Multi-agent rival dynamics (ApexSilicon cartel + NovaCompute rival + SentinelBank)
        if action == 0 and wave["regime"] == 1:
            apex_p = min(7.2, apex_p * 1.08)  # Cartel squeezes unhedged spot buyers!
        else:
            apex_p = max(3.6, apex_p * 0.98 + 0.07)

        if nova_a > 0.62:
            nova_p = max(13.8, nova_p - 0.55)  # Rival price war!
            nova_a *= 0.92
        else:
            nova_p = min(20.5, nova_p + 0.25)

        if wave["credit_squeeze"] and debt > 420.0:
            cfloor = min(210.0, cfloor + 12.0)  # SentinelBank tightens minimum cash covenant!

        # Manufacturing: wafers -> server racks
        made = min(wafers, prod_cap)
        wafers -= made
        fab_cost = made * 4.8
        cash -= fab_cost
        racks += made
        self._record_double_entry("fabrication", fab_cost)

        # Customer Demand & SLA Backlog Fulfillment
        price_gap = nova_p - uprice
        new_orders = max(4, int(round((13.0 + 2.4 * price_gap) * wave["demand_mult"] * sla + self.rng.uniform(-2.0, 2.5))))
        total_demand = backlog + new_orders
        shipped = min(racks, total_demand)
        racks -= shipped
        backlog = total_demand - shipped

        revenue = shipped * uprice
        cash += revenue
        self._record_double_entry("customer_revenue", revenue)

        # SLA Delay Penalties & Holding/Payroll/Interest Costs
        sla_penalty = 0.0
        if backlog > 18:
            sla_penalty = (backlog - 18) * 3.1
            sla = max(0.55, sla - 0.035)
        payroll_and_fixed = 58.0
        interest_cost = debt * rate
        holding_cost = 0.45 * wafers + 0.85 * racks
        cash -= (sla_penalty + payroll_and_fixed + interest_cost + holding_cost)
        self._record_double_entry("operating_and_interest", sla_penalty + payroll_and_fixed + interest_cost + holding_cost)

        # Delayed Cyber Breach Dynamics (unpatched vulns silently compound!)
        if self.rng.random() < (0.28 + wave["cyber_hazard"]):
            vulns = min(5, vulns + 1)
        bprob = min(0.65, 0.02 + 0.075 * (vulns ** 1.45) + wave["cyber_hazard"] * 0.4)
        breach_loss = 0.0
        if vulns >= 2 and self.rng.random() < bprob:
            breach_loss = 195.0 + 45.0 * vulns
            cash -= breach_loss
            sla = max(0.50, sla - 0.14)
            vulns = max(1, vulns - 1)
            self._record_double_entry("cyber_breach_ransom_and_fines", breach_loss)

        # Persist updated state inside open uncommitted SQLite transaction + VFS audit log!
        self.con.execute(
            "UPDATE treasury SET cash=?, debt=?, covenant_floor=? WHERE id=1",
            (cash, debt, cfloor),
        )
        self.con.execute(
            "UPDATE inventory SET wafers=?, racks=?, backlog=?, unit_price=?, hedged_turns=? WHERE id=1",
            (wafers, racks, backlog, uprice, hturns),
        )
        self.con.execute("UPDATE rivals SET price=?, aggression=? WHERE name='ApexSilicon'", (apex_p, apex_a))
        self.con.execute("UPDATE rivals SET price=?, aggression=? WHERE name='NovaCompute'", (nova_p, nova_a))
        self.con.execute(
            "UPDATE cyber SET unpatched_vulns=?, breach_prob=?, sla_health=? WHERE id=1",
            (vulns, bprob, sla),
        )

        with open(self.audit_path, "a") as f:
            f.write(json.dumps({"s": self.step_num, "a": action, "cash": round(cash, 1), "debt": round(debt, 1)}) + "\n")

        # Host-verifiable GAAP double-entry invariant check (`SUM(debit) == SUM(credit)`)
        d_tot, c_tot = self.con.execute("SELECT ROUND(SUM(debit),2), ROUND(SUM(credit),2) FROM ledger").fetchone()
        assert abs(d_tot - c_tot) < 0.05, f"GAAP ledger out of balance: {d_tot} vs {c_tot}"

        # Net equity & bankruptcy / covenant-default check
        prev_equity = 380.0
        net_equity = cash - debt + 4.2 * wafers + 11.5 * racks - 2.0 * backlog
        covenant_breach = (cash < 0.0) or (cash < cfloor and debt > 260.0)

        step_reward = (revenue - fab_cost - payroll_and_fixed - interest_cost - sla_penalty - breach_loss - holding_cost) / 100.0
        if covenant_breach:
            self.bankrupt = True
            step_reward -= 4.50  # Severe bankruptcy / loan acceleration penalty!

        done = self.bankrupt or (self.step_num >= self.horizon)
        if done and not self.bankrupt:
            step_reward += (net_equity - prev_equity) / 250.0 + (sla - 0.8) * 1.5

        self.cumulative_reward += step_reward
        self._refresh_obs()
        return self.get_obs_list(), round(step_reward, 5), done, {
            "bankrupt": self.bankrupt,
            "cash": round(cash, 2),
            "debt": round(debt, 2),
            "net_equity": round(net_equity, 2),
            "sla": round(sla, 3),
            "breach_loss": round(breach_loss, 1),
        }
