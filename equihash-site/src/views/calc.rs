use crate::data::{Coin, Data};
use crate::fmt;
use crate::views::layout::{ext, layout, Page};
use maud::{html, Markup, PreEscaped};
use serde::Deserialize;
use std::collections::BTreeMap;

/// Raw query values. Kept as strings so a bad value ("abc", "1e999", "-5") gets a clear message
/// on the form instead of a bare 400 from the query extractor.
#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct CalcQuery {
    pub coin: Option<String>,
    pub hashrate: Option<String>, // kSol/s
    pub watts: Option<String>,
    pub power: Option<String>,    // $/kWh
    pub fee: Option<String>,      // %
    pub hardware: Option<String>, // USD purchase price
    pub price: Option<String>,
    pub reward: Option<String>,
    pub nethash: Option<String>, // Sol/s
    pub blocktime: Option<String>,
}

/// Bounds for one calculator input. The same table drives server-side checks and the
/// `min`/`max`/`data-*` attributes that static/app.js uses for the live check.
pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub min: f64,
    /// true: the value must be strictly greater than `min` (zero is not allowed).
    pub min_exclusive: bool,
    pub max: f64,
}

pub const FIELDS: &[Field] = &[
    Field {
        name: "hashrate",
        label: "Hashrate",
        unit: "kSol/s",
        min: 0.0,
        min_exclusive: true,
        max: 1e9,
    },
    Field {
        name: "watts",
        label: "Power draw",
        unit: "W",
        min: 0.0,
        min_exclusive: false,
        max: 1e7,
    },
    Field {
        name: "power",
        label: "Electricity",
        unit: "$/kWh",
        min: 0.0,
        min_exclusive: false,
        max: 10.0,
    },
    Field {
        name: "fee",
        label: "Pool fee",
        unit: "%",
        min: 0.0,
        min_exclusive: false,
        max: 100.0,
    },
    Field {
        name: "hardware",
        label: "Hardware price",
        unit: "USD",
        min: 0.0,
        min_exclusive: false,
        max: 1e9,
    },
    Field {
        name: "price",
        label: "Coin price",
        unit: "USD",
        min: 0.0,
        min_exclusive: false,
        max: 1e9,
    },
    Field {
        name: "reward",
        label: "Block reward to miners",
        unit: "coins",
        min: 0.0,
        min_exclusive: true,
        max: 1e7,
    },
    Field {
        name: "nethash",
        label: "Network hashrate",
        unit: "Sol/s",
        min: 0.0,
        min_exclusive: true,
        max: 1e18,
    },
    Field {
        name: "blocktime",
        label: "Block time",
        unit: "s",
        min: 1.0,
        min_exclusive: false,
        max: 86400.0,
    },
];

pub fn field(name: &str) -> &'static Field {
    FIELDS
        .iter()
        .find(|f| f.name == name)
        .expect("known calculator field")
}

fn bound(v: f64) -> String {
    if v >= 1e6 {
        format!("{v:e}").replace("e", "×10^")
    } else {
        fmt::num_short(v)
    }
}

/// Parse and range-check one input. Empty or missing means "not given" (Ok(None)).
pub fn check(name: &str, raw: Option<&str>) -> Result<Option<f64>, String> {
    let f = field(name);
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let v: f64 = s.parse().map_err(|_| "Enter a number.".to_string())?;
    if !v.is_finite() {
        return Err("Enter a finite number.".into());
    }
    if name == "fee" && !(0.0..=100.0).contains(&v) {
        return Err("Pool fee must be between 0% and 100%.".into());
    }
    if v < 0.0 && f.min >= 0.0 {
        return Err("Can't be negative.".into());
    }
    if f.min_exclusive && v <= f.min {
        return Err(format!("Must be more than {}.", bound(f.min)));
    }
    if v < f.min {
        return Err(format!("Must be at least {} {}.", bound(f.min), f.unit));
    }
    if v > f.max {
        return Err(format!("Must be {} {} or less.", bound(f.max), f.unit));
    }
    Ok(Some(v))
}

pub struct Checked {
    pub values: BTreeMap<&'static str, Option<f64>>,
    pub errors: BTreeMap<&'static str, String>,
}

impl Checked {
    pub fn get(&self, k: &str) -> Option<f64> {
        self.values.get(k).copied().flatten()
    }
}

pub fn validate(q: &CalcQuery) -> Checked {
    let raw: [(&'static str, &Option<String>); 9] = [
        ("hashrate", &q.hashrate),
        ("watts", &q.watts),
        ("power", &q.power),
        ("fee", &q.fee),
        ("hardware", &q.hardware),
        ("price", &q.price),
        ("reward", &q.reward),
        ("nethash", &q.nethash),
        ("blocktime", &q.blocktime),
    ];
    let mut values = BTreeMap::new();
    let mut errors = BTreeMap::new();
    for (k, v) in raw {
        match check(k, v.as_deref()) {
            Ok(x) => {
                values.insert(k, x);
            }
            Err(e) => {
                values.insert(k, None);
                errors.insert(k, e);
            }
        }
    }
    Checked { values, errors }
}

pub struct Estimate {
    pub coins_day: f64,
    pub revenue_day: Option<f64>,
    pub power_day: f64,
    pub profit_day: Option<f64>,
}

/// Inputs copied from changing sources may describe a historical snapshot while looking current.
/// These gates apply only to automatic values. A value explicitly entered by the user remains a
/// scenario input, with no implied observation time.
pub const PRICE_CURRENT_MAX_AGE_SECS: i64 = 30 * 60;
pub const NETWORK_CURRENT_MAX_AGE_SECS: i64 = 15 * 60;
pub const POOL_POLICY_MAX_AGE_SECS: i64 = 7 * 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceState {
    Fresh,
    Stale,
    MissingTime,
    FutureTime,
    UserEntered,
}

impl SourceState {
    pub fn usable(self) -> bool {
        matches!(self, Self::Fresh | Self::UserEntered)
    }
}

pub fn source_state(
    observed_at: Option<&str>,
    user_entered: bool,
    now: chrono::DateTime<chrono::Utc>,
    max_age_secs: i64,
) -> SourceState {
    if user_entered {
        return SourceState::UserEntered;
    }
    let Some(at) = observed_at.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) else {
        return SourceState::MissingTime;
    };
    let age = (now - at.with_timezone(&chrono::Utc)).num_seconds();
    if age < 0 {
        SourceState::FutureTime
    } else if age <= max_age_secs {
        SourceState::Fresh
    } else {
        SourceState::Stale
    }
}

/// Calculator result with missingness preserved. `Some(0)` is a real zero; `None` means the
/// required input was not supplied. Electricity and operating margin therefore cannot silently
/// become zero when watts or an electricity rate is unknown.
pub struct ScenarioEstimate {
    pub coins_day: Option<f64>,
    pub revenue_day: Option<f64>,
    pub power_day: Option<f64>,
    pub profit_day: Option<f64>,
}

#[allow(clippy::too_many_arguments)]
pub fn estimate_scenario(
    hr_ksol: Option<f64>,
    watts: Option<f64>,
    power: Option<f64>,
    fee: Option<f64>,
    price: Option<f64>,
    reward: Option<f64>,
    net: Option<f64>,
    bt: Option<f64>,
) -> ScenarioEstimate {
    let power_day = match (watts, power) {
        (Some(w), Some(p)) if in_range("watts", w) && in_range("power", p) => {
            Some(w / 1000.0 * 24.0 * p)
        }
        _ => None,
    };
    let coins_day = match (hr_ksol, fee, reward, net, bt) {
        (Some(h), Some(f), Some(r), Some(n), Some(b))
            if in_range("hashrate", h)
                && in_range("fee", f)
                && in_range("reward", r)
                && in_range("nethash", n)
                && in_range("blocktime", b) =>
        {
            let share = ((h * 1000.0) / n).min(1.0);
            Some(share * (86400.0 / b) * r * (1.0 - f / 100.0))
        }
        _ => None,
    };
    let revenue_day = match (coins_day, price) {
        (Some(c), Some(p)) if in_range("price", p) => Some(c * p),
        _ => None,
    };
    let profit_day = match (revenue_day, power_day) {
        (Some(r), Some(p)) => Some(r - p),
        _ => None,
    };
    ScenarioEstimate {
        coins_day,
        revenue_day,
        power_day,
        profit_day,
    }
}

fn in_range(name: &str, v: f64) -> bool {
    check(name, Some(&v.to_string()))
        .map(|x| x.is_some())
        .unwrap_or(false)
}

/// Daily estimate. Returns None for any out-of-range input (same bounds as the form).
#[allow(clippy::too_many_arguments)]
pub fn estimate(
    hr_ksol: f64,
    watts: f64,
    power: f64,
    fee: f64,
    price: Option<f64>,
    reward: f64,
    net: f64,
    bt: f64,
) -> Option<Estimate> {
    let ok = in_range("hashrate", hr_ksol)
        && in_range("watts", watts)
        && in_range("power", power)
        && in_range("fee", fee)
        && price.map(|p| in_range("price", p)).unwrap_or(true)
        && in_range("reward", reward)
        && in_range("nethash", net)
        && in_range("blocktime", bt);
    if !ok {
        return None;
    }
    let scenario = estimate_scenario(
        Some(hr_ksol),
        Some(watts),
        Some(power),
        Some(fee),
        price,
        Some(reward),
        Some(net),
        Some(bt),
    );
    let coins_day = scenario.coins_day?;
    let power_day = scenario.power_day?;
    let revenue_day = scenario.revenue_day;
    Some(Estimate {
        coins_day,
        revenue_day,
        power_day,
        profit_day: revenue_day.map(|r| r - power_day),
    })
}

/// A per-machine estimate (machine ÷ network) only holds while the machine is a small part of the
/// network. At this share or more, adding it would itself move the estimate, so no figure is given.
/// The hardware page, the coin pages and the calculator (server and static/shared.js) all use it.
pub const OUTWEIGH_SHARE: f64 = 0.1;

pub fn outweighs_network(c: &Coin, hr_ksol: f64) -> bool {
    c.network
        .hashrate
        .map(|n| outweighs(hr_ksol, n))
        .unwrap_or(false)
}

fn outweighs(hr_ksol: f64, net: f64) -> bool {
    net > 0.0 && hr_ksol > 0.0 && hr_ksol * 1000.0 >= OUTWEIGH_SHARE * net
}

/// The calculator's version of the same rule, on whatever hashrate and network figure were
/// entered: the reason coins per day is n/a, or None when an estimate is meaningful.
/// Mirrored word for word by `shareGuard` in static/shared.js.
pub fn share_guard(hr_ksol: f64, net: f64) -> Option<String> {
    if !outweighs(hr_ksol, net) {
        return None;
    }
    let r = hr_ksol * 1000.0 / net;
    let how = if r >= 1.0 {
        format!("{r:.2}× the network estimate")
    } else {
        format!("{:.1}% of the network estimate", r * 100.0)
    };
    Some(format!(
        "Your hashrate is {how}. At 10% or more of the network a share-based estimate isn't meaningful: adding it would itself move the network hashrate and difficulty. Coins per day, revenue and operating margin are shown as n/a."
    ))
}

/// Why a per-machine figure is n/a.
pub fn per_day_na_reason(c: &Coin, hr_ksol: Option<f64>) -> &'static str {
    match (c.network.hashrate, hr_ksol) {
        (None, _) => "No network estimate is published, so there is no per-machine figure",
        (Some(_), Some(h)) if outweighs_network(c, h) => "One machine would be 10% or more of the network estimate, so a per-machine figure isn't meaningful",
        _ => "Block reward not sourced for this coin",
    }
}

/// Coins per day for a machine on a coin, using only sourced network data. None if anything is missing.
pub fn coins_per_day(c: &Coin, hr_ksol: f64, fee: f64) -> Option<f64> {
    if outweighs_network(c, hr_ksol) {
        return None;
    }
    let r = c.block_reward_miner.as_ref()?.value;
    estimate(
        hr_ksol,
        0.0,
        0.0,
        fee,
        None,
        r,
        c.network.hashrate?,
        c.network.block_time_target_s?,
    )
    .map(|e| e.coins_day)
}

fn money(v: Option<f64>) -> String {
    match v {
        Some(x) if x.abs() < 0.005 => "$0.00".into(),
        Some(x) if x <= -0.005 => format!("−${:.2}", -x),
        Some(x) => format!("${x:.2}"),
        None => fmt::NA.into(),
    }
}

fn coins(v: Option<f64>) -> String {
    match v {
        Some(x) if x >= 100.0 => format!("{x:.2}"),
        Some(x) if x >= 1.0 => format!("{x:.4}"),
        Some(x) => format!("{x:.6}"),
        None => fmt::NA.into(),
    }
}

pub fn render(d: &Data, q: &CalcQuery) -> Markup {
    let coins_list: Vec<_> = d.coins.iter().filter(|c| c.active()).collect();
    let coin_id = q.coin.clone().unwrap_or("zcash".into());
    let coin = coins_list
        .iter()
        .find(|c| c.id == coin_id)
        .or(coins_list.first())
        .cloned();
    let Some(coin) = coin else {
        return layout(
            d,
            Page {
                title: "Calculator",
                description: "",
                path: "/calculator",
                nav: "calculator",
            },
            html! {},
        );
    };
    let ck = validate(q);
    let z15 = coin.z15_compatible == Some(true);
    // Defaults: an Antminer Z15 Pro (from data/miners.json) on 200,9 coins, blank otherwise.
    let pro = d.miners.iter().find(|m| m.model.ends_with("Z15 Pro"));
    let pick = |k: &str, dflt: Option<f64>| -> Option<f64> {
        if ck.errors.contains_key(k) {
            None
        } else {
            ck.get(k).or(dflt)
        }
    };
    let hr = pick(
        "hashrate",
        if z15 {
            pro.and_then(|m| m.hashrate_ksol)
        } else {
            None
        },
    );
    let watts = pick("watts", if z15 { pro.and_then(|m| m.watts) } else { None });
    // Costs and pool terms have no honest universal default. Blank means unknown; an entered zero
    // remains zero and is never replaced by a fallback.
    let power = pick("power", None);
    let fee = pick("fee", None);
    let hardware = pick("hardware", None);
    let price = pick("price", coin.price_usd);
    let reward = pick("reward", coin.block_reward_miner.as_ref().map(|r| r.value));
    let net = pick("nethash", coin.network.hashrate);
    let bt = pick("blocktime", coin.network.block_time_target_s);
    let now = chrono::Utc::now();
    let was_entered = |raw: &Option<String>| {
        raw.as_deref()
            .map(str::trim)
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    };
    let price_state = source_state(
        coin.fetched_at.as_deref(),
        was_entered(&q.price),
        now,
        PRICE_CURRENT_MAX_AGE_SECS,
    );
    let network_state = source_state(
        coin.network.hashrate_observed_at.as_deref(),
        was_entered(&q.nethash),
        now,
        NETWORK_CURRENT_MAX_AGE_SECS,
    );
    let price_for_economics = price_state.usable().then_some(price).flatten();
    let net_for_economics = network_state.usable().then_some(net).flatten();
    let guard = match (hr, net_for_economics) {
        (Some(h), Some(n)) if ck.errors.is_empty() => share_guard(h, n),
        _ => None,
    };
    let est = if ck.errors.is_empty() && guard.is_none() {
        estimate_scenario(
            hr,
            watts,
            power,
            fee,
            price_for_economics,
            reward,
            net_for_economics,
            bt,
        )
    } else {
        ScenarioEstimate {
            coins_day: None,
            revenue_day: None,
            power_day: match (watts, power) {
                (Some(w), Some(p)) => Some(w / 1000.0 * 24.0 * p),
                _ => None,
            },
            profit_day: None,
        }
    };
    // Show what the user typed back to them when it was rejected.
    let raw_of = |k: &str| -> Option<String> {
        match k {
            "hashrate" => q.hashrate.clone(),
            "watts" => q.watts.clone(),
            "power" => q.power.clone(),
            "fee" => q.fee.clone(),
            "hardware" => q.hardware.clone(),
            "price" => q.price.clone(),
            "reward" => q.reward.clone(),
            "nethash" => q.nethash.clone(),
            _ => q.blocktime.clone(),
        }
    };
    let automatic_state = |observed_at: Option<&str>, max_age_secs: i64| match source_state(
        observed_at,
        false,
        now,
        max_age_secs,
    ) {
        SourceState::Fresh => "fresh",
        SourceState::Stale => "stale",
        SourceState::MissingTime => "missing_time",
        SourceState::FutureTime => "future_time",
        SourceState::UserEntered => unreachable!("automatic source state cannot be user-entered"),
    };
    let calc_json = serde_json::to_string(&coins_list.iter().map(|c| serde_json::json!({
        "id": c.id, "symbol": c.symbol, "label": c.label, "price": c.price_usd, "price_source": c.price_source,
        "price_observed_at": c.fetched_at,
        "price_status": automatic_state(c.fetched_at.as_deref(), PRICE_CURRENT_MAX_AGE_SECS),
        "reward": c.block_reward_miner.as_ref().map(|r| r.value), "reward_source": c.block_reward_miner.as_ref().and_then(|r| r.source_url.clone()),
        "reward_observed_at": c.block_reward_miner.as_ref().and_then(|r| r.fetched_at.clone()),
        "reward_note": c.block_reward_miner.as_ref().and_then(|r| r.note.clone()),
        "nethash": c.network.hashrate, "nethash_source": c.network.hashrate_source,
        "nethash_observed_at": c.network.hashrate_observed_at,
        "nethash_status": automatic_state(c.network.hashrate_observed_at.as_deref(), NETWORK_CURRENT_MAX_AGE_SECS),
        "nethash_blocks": c.network.hashrate_sample_blocks, "blocktime": c.network.block_time_target_s, "z15": c.z15_compatible, "source": c.source_url, "params": c.params(),
        "rule_status": "dataset_snapshot_not_version_pinned",
        "proposed_rules_included": false,
    })).collect::<Vec<_>>()).unwrap_or("[]".into());
    let pool_json = serde_json::to_string(
        &d.pools
            .iter()
            .filter(|p| p.active && !p.is_hashpower_marketplace())
            .map(|p| serde_json::json!({
                "id": p.id,
                "coin": p.coin_id,
                "name": p.name,
                "fee": p.fee_pct,
                "fee_observed_at": p.fee_observed_at,
                "fee_source": p.fee_source,
                "fee_max_age_seconds": POOL_POLICY_MAX_AGE_SECS,
                "schemes": p.schemes.iter().map(|s| serde_json::json!({"name": s.scheme, "fee": s.fee_pct})).collect::<Vec<_>>(),
                "payout_schemes": p.payout_schemes,
                "minimum_payout": p.min_payout,
                "minimum_payout_unit": p.min_payout_unit,
            }))
            .collect::<Vec<_>>(),
    )
    .unwrap_or("[]".into());
    let num_in = |name: &'static str, v: Option<f64>, unit: &str, hint: Markup| {
        let f = field(name);
        let err = ck.errors.get(name);
        let shown = if err.is_some() {
            raw_of(name)
        } else {
            v.map(fmt::num_short)
        };
        html! {
            div class={"row" @if err.is_some() { " invalid" }} {
                label for={"c-" (name)} { (f.label) }
                div class="input-unit" {
                    input type="number" inputmode="decimal" name=(name) id={"c-" (name)} step="any"
                        min=(f.min) max=(f.max) data-min-exclusive=[f.min_exclusive.then_some("1")] data-unit=(f.unit)
                        value=[shown] aria-invalid=[err.map(|_| "true")] aria-describedby={"e-" (name) " h-" (name)};
                    span class="unit" { (unit) }
                }
                p class="err" id={"e-" (name)} role="alert" hidden[err.is_none()] { (err.cloned().unwrap_or_default()) }
                p class="hint" id={"h-" (name)} { (hint) }
            }
        }
    };
    let e30 = |v: Option<f64>| v.map(|x| x * 30.0);
    let e365 = |v: Option<f64>| v.map(|x| x * 365.0);
    let example = match (pro.and_then(|m| m.hashrate_ksol), pro.and_then(|m| m.watts)) {
        (Some(example_hr), Some(example_watts)) if z15 => estimate(
            example_hr,
            example_watts,
            0.08,
            1.0,
            price,
            reward.unwrap_or(0.0),
            net.unwrap_or(0.0),
            bt.unwrap_or(0.0),
        ),
        _ => None,
    };
    let source_text = |state: SourceState, at: Option<&str>, limit: &str| match state {
        SourceState::UserEntered => "User-entered scenario; source age is not asserted.".into(),
        SourceState::Fresh => format!("Observed {} · current window {limit}.", fmt::date(at)),
        SourceState::Stale => format!(
            "Observed {} · outside the {limit} current-data window; current economics withheld.",
            fmt::date(at)
        ),
        SourceState::MissingTime => {
            "Observation time unavailable; current economics withheld.".into()
        }
        SourceState::FutureTime => {
            "Observation time is in the future; current economics withheld.".into()
        }
    };
    let missing_inputs = [
        (hr.is_none(), "hashrate"),
        (fee.is_none(), "pool fee"),
        (reward.is_none(), "miner reward"),
        (net_for_economics.is_none(), "current network hashrate"),
        (price_for_economics.is_none(), "current coin price"),
        (bt.is_none(), "block time"),
    ]
    .into_iter()
    .filter_map(|(missing, label)| missing.then_some(label))
    .collect::<Vec<_>>();
    layout(d, Page { title: "Zcash and Equihash mining calculator", description: "Estimate Zcash and Equihash mining revenue, electricity cost and operating margin for a Z15 Pro or custom hashrate using sourced network data.", path: "/calculator", nav: "calculator" }, html! {
        div class="wrap page" {
            header class="page-head calculator-head" {
                p class="eyebrow" { "MINING ECONOMICS" }
                h1 { "Zcash and Equihash mining calculator" }
                p class="lede" { "Estimate revenue, electricity cost and operating margin for one machine or a farm. It assumes the selected network hashrate, price and average luck hold, and excludes hardware cost, tax, downtime, stale shares, payout variance, hosting and import charges." }
                @if let Some(example) = &example {
                    aside class="calc-answer" aria-label="Current Z15 Pro example" {
                        strong { "Z15 Pro example: " }
                        "At 840 kSol/s, 2,780 W, $0.08/kWh and a 1% pool fee, the retained " (coin.symbol) " snapshot estimates "
                        (money(example.revenue_day)) " gross and " (money(example.profit_day)) " operating margin per day ("
                        (money(e30(example.profit_day))) " per 30 days; " (money(e365(example.profit_day))) " per year). "
                        a href="/calculator?coin=zcash&hashrate=840&watts=2780&power=0.08&fee=1" { "Load these assumptions" }
                        ". Data observed " time datetime=[coin.network.hashrate_observed_at.as_deref()] { (fmt::utc(coin.network.hashrate_observed_at.as_deref())) } "."
                    }
                }
            }
            div class="calc" {
                form class="calc-form" method="get" action="/calculator" id="calc" novalidate {
                    div class="row" {
                        label for="c-coin" { "Coin" }
                        select name="coin" id="c-coin" {
                            @for (label, cs) in d.param_groups(true) {
                                optgroup label=(label) data-rank-list {
                                    @for c in &cs { option value=(c.id) selected[c.id == coin.id] data-rank-id=(c.id) { (c.name) " (" (c.symbol) ")" } }
                                }
                            }
                        }
                    }
                    div class="row" {
                        label for="c-rate-basis" { "Hashrate basis" }
                        select id="c-rate-basis" data-local-setup="rateBasis" {
                            option value="nameplate" { "Manufacturer nameplate" }
                            option value="active" { "Active-device average" }
                            option value="accepted" { "Pool-accepted effective rate" }
                        }
                        p class="hint" { "Choose what the hashrate represents. Accepted effective rate already includes rejected or unavailable work; this calculator does not deduct it again. Electricity still follows the entered wall power." }
                    }
                    div class="row" {
                        label for="c-pool" { "Pool" }
                        select id="c-pool" data-local-setup="poolId" {
                            option value="" { "No pool selected" }
                        }
                        p class="hint" id="h-pool" { "Optional. The choice stays in this browser and is not placed in the URL." }
                    }
                    div class="row" {
                        label for="c-product" { "Pool product" }
                        select id="c-product" data-local-setup="productId" disabled {
                            option value="" { "Select a pool first" }
                        }
                        p class="hint" id="h-product" { "Payout scheme, fee and threshold are separate pool terms. Missing terms remain unknown." }
                    }
                    div class="presets" {
                        span { "Fill in a machine:" }
                        @for m in &d.miners { button type="button" class="preset" data-hr=[m.hashrate_ksol] data-w=[m.watts] title={(m.maker) " " (m.model) ": " (fmt::opt_num(m.hashrate_ksol)) " kSol/s, " (fmt::int(m.watts)) " W"} { (m.model.replace("Antminer ", "").replace(" ZMaster", "")) } }
                    }
                    fieldset {
                        legend { "Your side" }
                        (num_in("hashrate", hr, "kSol/s", html! {}))
                        (num_in("watts", watts, "W", html! {}))
                        (num_in("power", power, "$/kWh", html! {}))
                        (num_in("fee", fee, "%", html! { "0 to 100. Check your pool's page; the " a href="/" { "pool table" } " lists them." }))
                        (num_in("hardware", hardware, "USD", html! { "Optional purchase price for a simple payback period. Tax, freight, financing and resale value remain outside the estimate." }))
                    }
                    fieldset {
                        legend { "Network side " span { "(filled from sources, edit freely)" } }
                        (num_in("price", price, "USD", html! { @if q.price.is_none() && coin.price_usd.is_some() { "miningpoolstats price feed" } @else if price.is_none() { "No sourced price for this coin. Enter one." } }))
                        (num_in("reward", reward, &coin.symbol, html! { @if let Some(r) = &coin.block_reward_miner { @if let Some(u) = &r.source_url { "Miner share of the block reward, from " (ext(u, &fmt::host(Some(u)).split('/').next().unwrap_or("").to_string())) "." } @if let Some(n) = &r.note { " " span class="reward-note" id="o-reward-note" { (n) } } } @else { "Not sourced for this coin. Enter it from the coin's explorer." } }))
                        (num_in("nethash", net, "Sol/s", nethash_hint(coin)))
                        (num_in("blocktime", bt, "s", html! { "Target block time" }))
                    }
                    section class="calc-source-contract" aria-labelledby="calc-source-title" {
                        h2 id="calc-source-title" { "Input status" }
                        dl class="facts" {
                            div { dt { "Price" } dd id="s-price" { (source_text(price_state, coin.fetched_at.as_deref(), "30-minute")) } }
                            div { dt { "Network rate" } dd id="s-nethash" { (source_text(network_state, coin.network.hashrate_observed_at.as_deref(), "15-minute")) } }
                            div { dt { "Pool fee" } dd id="s-fee" { @if fee.is_some() { "User-entered scenario; source age is not asserted." } @else { "Unknown until entered or a dated pool product is selected." } } }
                            div { dt { "Rule basis" } dd id="s-rules" { "Dataset snapshot; no version-pinned consensus branch is asserted." } }
                        }
                        p class="small" { "Proposed rule changes are excluded. If an active branch or epoch cannot be established from reviewed protocol evidence, this remains a scenario rather than current chain accounting." }
                    }
                    button class="btn nojs-only" type="submit" { "Calculate" }
                }
                section class="calc-out" id="calc-out" aria-live="polite" {
                    h2 { "Estimate for " span id="o-name" { (coin.label) } }
                    p class="calc-bad" id="o-bad" hidden[ck.errors.is_empty()] { "Some inputs are out of range. Fix the marked fields and the figures will come back." }
                    p class="calc-bad" id="o-guard" hidden[guard.is_none()] { (guard.clone().unwrap_or_default()) }
                    p class="calc-bad" id="o-missing" hidden[missing_inputs.is_empty()] {
                        "Estimate incomplete: " (missing_inputs.join(", ")) ". Unknown inputs are not treated as zero."
                    }
                    table class="ledger" {
                        thead { tr { th {} th class="num" { "per day" } th class="num" { "per 30 days" } th class="num" { "per year" } } }
                        tbody {
                            tr { th { "Expected pool-credit basis" } td class="num" { span id="o-coins" { (coins(est.coins_day)) } " " span class="sym" { (coin.symbol) } } td class="num" { span id="o-coins30" { (coins(e30(est.coins_day))) } " " span class="sym" { (coin.symbol) } } td class="num" { span id="o-coins365" { (coins(e365(est.coins_day))) } " " span class="sym" { (coin.symbol) } } }
                            tr { th { "Estimated revenue" } td class="num" id="o-rev" { (money(est.revenue_day)) } td class="num" id="o-rev30" { (money(e30(est.revenue_day))) } td class="num" id="o-rev365" { (money(e365(est.revenue_day))) } }
                            tr { th { "Electricity" } td class="num" id="o-pow" { (money(est.power_day.map(|p| -p))) } td class="num" id="o-pow30" { (money(e30(est.power_day.map(|p| -p)))) } td class="num" id="o-pow365" { (money(e365(est.power_day.map(|p| -p)))) } }
                            tr class="total" { th { "Estimated operating margin" } td class="num" id="o-profit" { (money(est.profit_day)) } td class="num" id="o-profit30" { (money(e30(est.profit_day))) } td class="num" id="o-profit365" { (money(e365(est.profit_day))) } }
                        }
                    }
                    dl class="facts" {
                        div { dt { "Your share of the network" } dd id="o-share" { (match (hr, net_for_economics) { (Some(h), Some(n)) if est.coins_day.is_some() => fmt::pct(Some(h * 1000.0 / n * 100.0)), _ => fmt::NA.into() }) } }
                        div { dt { "Break-even electricity price" } dd id="o-be" { (match (est.revenue_day, watts) { (Some(r), Some(w)) if w > 0.0 => format!("${:.3}/kWh", r / (w / 1000.0 * 24.0)), _ => fmt::NA.into() }) } }
                        div { dt { "Simple hardware payback" } dd id="o-payback" { (match (hardware, est.profit_day) { (Some(cost), Some(margin)) if cost >= 0.0 && margin > 0.0 => format!("{:.0} days ({:.1} months)", cost / margin, cost / margin / 30.4), _ => fmt::NA.into() }) } }
                    }
                    section class="fee-sensitivity" aria-labelledby="fee-sensitivity-title" {
                        h3 id="fee-sensitivity-title" { "Pool-fee sensitivity" }
                        p class="small" { "Same machine, network, coin price and electricity assumptions; only the pool fee changes." }
                        div class="table-scroll" { table class="data mini" {
                            thead { tr { th { "Pool fee" } th class="num" { "Margin / day" } th class="num" { "Margin / 30 days" } } }
                            tbody { @for sensitivity_fee in [0.0, 1.0, 2.0, 3.0] {
                                @let sensitivity = if guard.is_none() { estimate_scenario(hr, watts, power, Some(sensitivity_fee), price_for_economics, reward, net_for_economics, bt) } else { ScenarioEstimate { coins_day: None, revenue_day: None, power_day: est.power_day, profit_day: None } };
                                tr { th { (format!("{sensitivity_fee:.0}%")) } td class="num" id={"o-fee-" (sensitivity_fee as u8)} { (money(sensitivity.profit_day)) } td class="num" id={"o-fee30-" (sensitivity_fee as u8)} { (money(e30(sensitivity.profit_day))) } }
                            } }
                        } }
                    }
                    div class="calc-share-row js-only" {
                        button class="btn" type="button" id="calc-share" { "Copy shareable assumptions" }
                        span id="calc-share-status" role="status" aria-live="polite" {}
                    }
                    p class="small" { "Expected pool-credit basis = (your hashrate ÷ compatible network hashrate) × (86,400 ÷ target block time) × miner reward × (1 − selected pool fee). This steady-state model does not prove what a pool credited. Merged-mined auxiliary coins are excluded and electricity is counted once." }
                    p class="small" id="o-note" hidden[z15] { (coin.label) " uses Equihash " (coin.params()) @if coin.nk() == Some((200, 9)) { " with a different hash function" } ". The Antminer presets are built for Zcash's Equihash 200,9 and won't mine it." }
                    section class="calc-reconciliation" id="calc-reconciliation" aria-labelledby="reconciliation-title" {
                        h2 id="reconciliation-title" { "Compare with a pool result" }
                        p { "These optional amounts stay in this browser. Do not enter a wallet seed, private key, password or pool credential." }
                        div class="row" {
                            label for="c-period-days" { "Comparison period" }
                            div class="input-unit" { input type="number" inputmode="decimal" id="c-period-days" min="0.0001" max="366" step="any" data-local-setup="periodDays"; span class="unit" { "days" } }
                        }
                        div class="row" {
                            label for="c-credited" { "Credited by pool" }
                            div class="input-unit" { input type="number" inputmode="decimal" id="c-credited" min="0" step="any" data-local-setup="credited"; span class="unit sym" { (coin.symbol) } }
                        }
                        div class="row" {
                            label for="c-matured" { "Matured" }
                            div class="input-unit" { input type="number" inputmode="decimal" id="c-matured" min="0" step="any" data-local-setup="matured"; span class="unit sym" { (coin.symbol) } }
                        }
                        div class="row" {
                            label for="c-withdrawable" { "Withdrawable" }
                            div class="input-unit" { input type="number" inputmode="decimal" id="c-withdrawable" min="0" step="any" data-local-setup="withdrawable"; span class="unit sym" { (coin.symbol) } }
                        }
                        dl class="facts" {
                            div { dt { "Expected" } dd id="x-expected" { (fmt::NA) } }
                            div { dt { "Credited" } dd id="x-credited" { (fmt::NA) } }
                            div { dt { "Matured" } dd id="x-matured" { (fmt::NA) } }
                            div { dt { "Withdrawable" } dd id="x-withdrawable" { (fmt::NA) } }
                        }
                        p class="calc-bad" id="x-attribution" { "Attribution unavailable: this page has no time-aligned historical network, accepted-work, pool-accounting or payout-window record for the entered period. A difference alone does not establish underpayment, fee error or pool fault." }
                        p class="small" { strong { "Expected" } " is a model result. " strong { "Credited" } " is what the pool ledger assigned. " strong { "Matured" } " has passed the pool or chain's stated confirmation stage. " strong { "Withdrawable" } " also depends on threshold, settlement and account policy. These stages are not interchangeable." }
                        button class="btn" type="button" id="clear-local-setup" { "Forget saved setup" }
                        p class="small" id="setup-storage-status" { "Saved only in local browser storage; no account is created." }
                    }
                }
            }
        }
        script type="application/json" id="calc-data" { (PreEscaped(super::escape_script_json(&calc_json))) }
        script type="application/json" id="calc-pool-data" { (PreEscaped(super::escape_script_json(&pool_json))) }
        script src="/static/calc-workflow.js?v=1" defer {}
    })
}

/// Names where the prefilled network hashrate was read, rather than assuming miningpoolstats.
fn nethash_hint(c: &crate::data::Coin) -> Markup {
    let n = &c.network;
    match (n.hashrate, n.hashrate_source.as_deref()) {
        (Some(_), Some(u)) if u.starts_with("http") => html! {
            "Network estimate from " (ext(u, &fmt::host(Some(u)).split('/').next().unwrap_or("").to_string()))
            @if let Some(b) = n.hashrate_sample_blocks { ", over the previous " (b) " blocks" }
        },
        (Some(_), _) => html! { "Network estimate" },
        _ => html! { "Not published. Enter it." },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(pairs: &[(&str, &str)]) -> CalcQuery {
        let mut c = CalcQuery::default();
        for (k, v) in pairs {
            let v = Some(v.to_string());
            match *k {
                "coin" => c.coin = v,
                "hashrate" => c.hashrate = v,
                "watts" => c.watts = v,
                "power" => c.power = v,
                "fee" => c.fee = v,
                "price" => c.price = v,
                "reward" => c.reward = v,
                "nethash" => c.nethash = v,
                "blocktime" => c.blocktime = v,
                _ => {}
            }
        }
        c
    }

    #[test]
    fn fee_must_be_between_0_and_100() {
        assert!(check("fee", Some("101")).is_err());
        assert!(check("fee", Some("100.0001")).is_err());
        assert!(check("fee", Some("-0.5")).is_err());
        assert_eq!(check("fee", Some("0")).unwrap(), Some(0.0));
        assert_eq!(check("fee", Some("100")).unwrap(), Some(100.0));
        assert_eq!(check("fee", Some("2.5")).unwrap(), Some(2.5));
    }

    #[test]
    fn no_negatives_anywhere() {
        for f in FIELDS {
            assert!(check(f.name, Some("-1")).is_err(), "{} accepted -1", f.name);
        }
    }

    #[test]
    fn rejects_garbage_nan_and_infinity() {
        for bad in ["abc", "NaN", "inf", "-inf", "1e999", "1,5"] {
            assert!(check("hashrate", Some(bad)).is_err(), "accepted {bad}");
        }
    }

    #[test]
    fn zero_rules() {
        assert!(check("hashrate", Some("0")).is_err());
        assert!(check("nethash", Some("0")).is_err());
        assert!(check("reward", Some("0")).is_err());
        assert!(check("blocktime", Some("0")).is_err());
        assert_eq!(check("watts", Some("0")).unwrap(), Some(0.0));
        assert_eq!(check("power", Some("0")).unwrap(), Some(0.0));
        assert_eq!(check("price", Some("0")).unwrap(), Some(0.0));
    }

    #[test]
    fn upper_bounds() {
        assert!(check("power", Some("10.01")).is_err());
        assert!(check("hashrate", Some("2e9")).is_err());
        assert!(check("blocktime", Some("90000")).is_err());
        assert!(check("watts", Some("2e7")).is_err());
    }

    #[test]
    fn empty_means_not_given() {
        assert_eq!(check("price", None).unwrap(), None);
        assert_eq!(check("price", Some("  ")).unwrap(), None);
    }

    #[test]
    fn unknown_costs_do_not_become_zero_but_entered_zero_is_preserved() {
        let unknown = estimate_scenario(
            Some(840.0),
            Some(2780.0),
            None,
            Some(0.0),
            Some(100.0),
            Some(1.25),
            Some(30e9),
            Some(75.0),
        );
        assert!(unknown.coins_day.is_some());
        assert_eq!(unknown.power_day, None);
        assert_eq!(unknown.profit_day, None);

        let known_zero = estimate_scenario(
            Some(840.0),
            Some(2780.0),
            Some(0.0),
            Some(0.0),
            Some(100.0),
            Some(1.25),
            Some(30e9),
            Some(75.0),
        );
        assert_eq!(known_zero.power_day, Some(0.0));
        assert_eq!(known_zero.profit_day, known_zero.revenue_day);
    }

    #[test]
    fn automatic_input_age_has_an_inclusive_gate_and_future_is_invalid() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-10-08T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(
            source_state(
                Some("2026-10-08T11:30:00Z"),
                false,
                now,
                PRICE_CURRENT_MAX_AGE_SECS
            ),
            SourceState::Fresh
        );
        assert_eq!(
            source_state(
                Some("2026-10-08T11:29:59Z"),
                false,
                now,
                PRICE_CURRENT_MAX_AGE_SECS
            ),
            SourceState::Stale
        );
        assert_eq!(
            source_state(Some("2026-10-08T12:00:01Z"), false, now, 900),
            SourceState::FutureTime
        );
        assert_eq!(
            source_state(None, false, now, 900),
            SourceState::MissingTime
        );
        assert_eq!(
            source_state(Some("old"), true, now, 900),
            SourceState::UserEntered
        );
    }

    #[test]
    fn validate_collects_every_error() {
        let c = validate(&q(&[("fee", "150"), ("watts", "-3"), ("hashrate", "840")]));
        assert!(c.errors.contains_key("fee"));
        assert!(c.errors.contains_key("watts"));
        assert!(!c.errors.contains_key("hashrate"));
        assert_eq!(c.get("hashrate"), Some(840.0));
        assert_eq!(c.get("fee"), None);
    }

    #[test]
    fn estimate_refuses_out_of_range_inputs() {
        assert!(estimate(840.0, 2780.0, 0.08, 150.0, Some(1.0), 1.25, 3e10, 75.0).is_none());
        assert!(estimate(840.0, 2780.0, 0.08, -1.0, Some(1.0), 1.25, 3e10, 75.0).is_none());
        assert!(estimate(840.0, -1.0, 0.08, 1.0, Some(1.0), 1.25, 3e10, 75.0).is_none());
        assert!(estimate(840.0, 2780.0, 0.08, 1.0, Some(-1.0), 1.25, 3e10, 75.0).is_none());
        let e = estimate(840.0, 2780.0, 0.08, 100.0, Some(1.0), 1.25, 3e10, 75.0).unwrap();
        assert_eq!(e.coins_day, 0.0);
    }

    #[test]
    fn estimate_math() {
        // 840 kSol/s on a 30 GSol/s network, 75 s blocks, 1.25 reward, 1% fee
        let e = estimate(840.0, 2780.0, 0.08, 1.0, Some(100.0), 1.25, 3e10, 75.0).unwrap();
        let expect = 840e3 / 3e10 * (86400.0 / 75.0) * 1.25 * 0.99;
        assert!((e.coins_day - expect).abs() < 1e-12);
        assert!((e.power_day - 2.78 * 24.0 * 0.08).abs() < 1e-9);
    }

    #[test]
    fn no_per_machine_figure_when_one_machine_outweighs_the_network() {
        let mut c = Coin {
            block_reward_miner: Some(crate::data::Reward {
                value: 8.4,
                ..Default::default()
            }),
            ..Default::default()
        };
        c.network.hashrate = Some(506_255.0);
        c.network.block_time_target_s = Some(75.0);
        assert_eq!(
            coins_per_day(&c, 840.0, 1.0),
            None,
            "a Z15 Pro is bigger than the Wcash network"
        );
        assert!(per_day_na_reason(&c, Some(840.0)).contains("10%"));
        assert!(
            coins_per_day(&c, 10.0, 1.0).is_some(),
            "a small share still gets a figure"
        );
        c.network.hashrate = None;
        assert!(per_day_na_reason(&c, Some(840.0)).starts_with("No network estimate"));
    }

    #[test]
    fn share_is_capped_at_the_whole_network() {
        let e = estimate(1e8, 0.0, 0.0, 0.0, None, 1.0, 1e3, 60.0).unwrap();
        assert!((e.coins_day - 1440.0).abs() < 1e-9);
    }

    const GUARD_840: &str = "Your hashrate is 1.61× the network estimate. At 10% or more of the network a share-based estimate isn't meaningful: adding it would itself move the network hashrate and difficulty. Coins per day, revenue and operating margin are shown as n/a.";

    #[test]
    fn share_guard_matches_the_hardware_rule() {
        // Same literal as scripts/client.test.mjs, so server and client say the same thing.
        assert_eq!(share_guard(840.0, 522_000.0).as_deref(), Some(GUARD_840));
        assert!(
            share_guard(52.2, 522_000.0)
                .unwrap()
                .contains("10.0% of the network estimate"),
            "10% is inclusive"
        );
        assert!(share_guard(52.1, 522_000.0).is_none());
        assert!(share_guard(840.0, 0.0).is_none() && share_guard(0.0, 1.0).is_none());
    }

    #[test]
    fn calculator_shows_na_not_a_capped_share_for_a_z15_pro_on_wcash() {
        let d = crate::data::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data"))
            .unwrap();
        let page = render(
            &d,
            &q(&[
                ("coin", "wcash"),
                ("hashrate", "840"),
                ("watts", "2780"),
                ("power", "0.08"),
                ("fee", "1"),
                ("nethash", "522000"),
                ("blocktime", "75"),
            ]),
        )
        .into_string();
        assert!(page.contains("id=\"o-guard\">Your hashrate is 1.61× the network estimate. At 10% or more of the network a share-based estimate isn"), "guard shown");
        assert!(
            page.contains("id=\"o-coins\">n/a<")
                && page.contains("id=\"o-share\">n/a<")
                && page.contains("id=\"o-rev\">n/a<")
        );
        assert!(!page.contains("10,148") && !page.contains("10148") && !page.contains("100.0%"));
        assert!(
            page.contains("id=\"o-pow\">−$5.34<"),
            "electricity still shows"
        );
        // The WEC reward note: the subsidy ramps until height 40,000.
        assert!(
            page.contains("ramps up every block until height 40,000"),
            "reward note"
        );
        // A small farm still gets a figure.
        let page = render(
            &d,
            &q(&[
                ("coin", "wcash"),
                ("hashrate", "10"),
                ("fee", "1"),
                ("nethash", "522000"),
                ("blocktime", "75"),
            ]),
        )
        .into_string();
        assert!(page.contains("id=\"o-guard\" hidden") && !page.contains("id=\"o-coins\">n/a<"));
    }

    #[test]
    fn calculator_exposes_rule_and_balance_semantics_without_claiming_attribution() {
        let d = crate::data::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data"))
            .unwrap();
        let page = render(
            &d,
            &q(&[
                ("coin", "zcash"),
                ("hashrate", "840"),
                ("watts", "2780"),
                ("power", "0"),
                ("fee", "0"),
                ("price", "100"),
                ("reward", "1.25"),
                ("nethash", "30000000000"),
                ("blocktime", "75"),
            ]),
        )
        .into_string();
        assert!(
            page.contains("Known zero") || page.contains("Unknown inputs are not treated as zero")
        );
        assert!(page.contains("no version-pinned consensus branch is asserted"));
        assert!(page.contains("Proposed rule changes are excluded"));
        assert!(page.contains("Expected</strong>") && page.contains("Credited</strong>"));
        assert!(page.contains("Attribution unavailable"));
        assert!(page.contains("calc-workflow.js"));
        assert!(page.contains("per year") && page.contains("Pool-fee sensitivity"));
        assert!(page.contains("Copy shareable assumptions"));
        assert!(page.contains("Break-even electricity price"));
        assert!(
            page.contains("id=\"o-pow\">$0.00<"),
            "entered zero power rate is a known zero"
        );
    }
}
