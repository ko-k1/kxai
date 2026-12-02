//! The orchestration benchmark against a real model (I-024 S2).
//!
//! Task set 1, the offline scenarios with no planted defect and a human who
//! allows, runs through the same harness on the model a `~/.koteli` profile
//! configures, under a dollar cap the run must be given. A real model's
//! answers vary, so the scorecard reports each scenario's spread over its
//! repeats, and the test asserts only what must hold whatever the model
//! answers. Run it with
//! `KOTELI_BENCH_BUDGET_USD=0.50 cargo test -p koteli-application orchestration_benchmark_live -- --ignored --nocapture`.
//!
//! With `KOTELI_BENCH_TASK_SET=2` it runs task set 2 instead (I-024 S3):
//! past multi-file koteli changes, each on a fresh checkout of its parent
//! commit with the real code graph and the real typecheck and lint, which
//! build in a warm slot (`KOTELI_BENCH_SLOT`, default `target/bench-slot`).

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;

use koteli_infrastructure::model::provider::{
    create_backend, provider_env_var_names, provider_needs_api_key,
};
use koteli_protocol::TaskStats;
use koteli_shared::config_dir;
use serde_json::Value;

use super::*;

const PROFILE_VAR: &str = "KOTELI_BENCH_PROFILE";
const BUDGET_VAR: &str = "KOTELI_BENCH_BUDGET_USD";
const REPEATS_VAR: &str = "KOTELI_BENCH_REPEATS";
const DEADLINE_VAR: &str = "KOTELI_BENCH_DEADLINE_SECS";
const OUT_VAR: &str = "KOTELI_BENCH_OUT";
const TASK_SET_VAR: &str = "KOTELI_BENCH_TASK_SET";
const SLOT_VAR: &str = "KOTELI_BENCH_SLOT";
/// The profile a chat delegates under unless it names another; it inherits
/// `[default]`'s provider, model, and key.
const DEFAULT_PROFILE: &str = "build";
const DEFAULT_REPEATS: usize = 3;
const DEFAULT_DEADLINE_SECS: u64 = 600;

/// Why a live run would not start. No message carries a key.
#[derive(Debug, PartialEq)]
enum Refusal {
    Config(String),
    NoProfile {
        name: String,
        known: Vec<String>,
    },
    NotReal {
        profile: String,
    },
    NoKey {
        profile: String,
        provider: String,
        variables: Vec<String>,
    },
    NoPrice {
        profile: String,
        model: String,
    },
    NoBudget,
    BadNumber {
        variable: &'static str,
        value: String,
    },
    Backend(String),
    UnknownTaskSet(String),
    /// A task set 2 change could not be checked out as its fixture says.
    Checkout(String),
}

/// Which tasks a live run delegates.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TaskSet {
    /// Task set 1: the offline scenarios with no planted defect.
    Scenarios,
    /// Task set 2: past koteli changes on checkouts of their parents.
    History,
}

impl TaskSet {
    /// `value` of `KOTELI_BENCH_TASK_SET`: 1 when unset.
    fn parse(value: Option<String>) -> Result<Self, Refusal> {
        match value.as_deref().map(str::trim) {
            None | Some("1") => Ok(Self::Scenarios),
            Some("2") => Ok(Self::History),
            Some(other) => Err(Refusal::UnknownTaskSet(other.to_owned())),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(message) => {
                write!(
                    formatter,
                    "the ~/.koteli configuration was not read: {message}"
                )
            }
            Self::NoProfile { name, known } => write!(
                formatter,
                "no profile `{name}` in ~/.koteli/agents.toml (profiles: {}); set {PROFILE_VAR} \
                 to one",
                if known.is_empty() {
                    "none".to_owned()
                } else {
                    known.join(", ")
                }
            ),
            Self::NotReal { profile } => write!(
                formatter,
                "profile `{profile}` uses the offline `mock` provider; the live benchmark needs a \
                 real model"
            ),
            Self::NoKey {
                profile,
                provider,
                variables,
            } => write!(
                formatter,
                "profile `{profile}` ({provider}) has no API key: set its `api-key`, or {} in the \
                 environment or ~/.koteli/.env",
                variables.join(" or ")
            ),
            Self::NoPrice { profile, model } => write!(
                formatter,
                "no [prices.models.\"{model}\"] in ~/.koteli/koteli.toml for profile `{profile}`: \
                 without a price no budget can be enforced"
            ),
            Self::NoBudget => write!(
                formatter,
                "{BUDGET_VAR} is required: the most, in US dollars, the whole run may spend"
            ),
            Self::BadNumber { variable, value } => {
                write!(formatter, "{variable} = `{value}` is not a positive number")
            }
            Self::Backend(message) => {
                write!(formatter, "the model backend was not built: {message}")
            }
            Self::UnknownTaskSet(value) => {
                write!(
                    formatter,
                    "{TASK_SET_VAR} = `{value}` names no task set: use 1 or 2"
                )
            }
            Self::Checkout(message) => write!(formatter, "task set 2: {message}"),
        }
    }
}

/// A live run's settings. It holds the profile's key, so it has no `Debug`
/// and is never printed; [`LiveConfig::label`] names what it calls.
struct LiveConfig {
    profile_name: String,
    profile: AgentProfile,
    api_key: Option<String>,
    prices: PriceTable,
    budget_micro_usd: u64,
    repeats: usize,
    deadline: Duration,
    out: Option<PathBuf>,
    task_set: TaskSet,
    /// Where task set 2's validation keeps its warm build.
    slot: Option<PathBuf>,
}

impl LiveConfig {
    /// The settings `env` names over the user's `profiles` and `prices`, or
    /// why the run must not start. It never falls back to a scripted model.
    fn resolve(
        env: impl Fn(&str) -> Option<String>,
        profiles: &HashMap<String, AgentProfile>,
        prices: &PriceTable,
    ) -> Result<Self, Refusal> {
        let set = |name: &str| env(name).filter(|value| !value.trim().is_empty());
        let profile_name = set(PROFILE_VAR).unwrap_or_else(|| DEFAULT_PROFILE.to_owned());
        let Some(profile) = profiles.get(&profile_name) else {
            let mut known: Vec<String> = profiles.keys().cloned().collect();
            known.sort();
            return Err(Refusal::NoProfile {
                name: profile_name,
                known,
            });
        };
        if profile.provider.is_empty() || profile.provider == "mock" {
            return Err(Refusal::NotReal {
                profile: profile_name,
            });
        }
        let variables = provider_env_var_names(&profile.provider);
        let api_key = Some(profile.api_key.clone())
            .filter(|key| !key.trim().is_empty())
            .or_else(|| variables.iter().find_map(|name| set(name)));
        if api_key.is_none() && provider_needs_api_key(&profile.provider) {
            return Err(Refusal::NoKey {
                profile: profile_name,
                provider: profile.provider.clone(),
                variables,
            });
        }
        if !prices.models.contains_key(&profile.model) {
            return Err(Refusal::NoPrice {
                profile: profile_name,
                model: profile.model.clone(),
            });
        }
        let budget = set(BUDGET_VAR).ok_or(Refusal::NoBudget)?;
        let budget_micro_usd = budget
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|dollars| dollars.is_finite() && *dollars > 0.0)
            .map(|dollars| (dollars * 1_000_000.0).round() as u64)
            .filter(|micro| *micro > 0)
            .ok_or(Refusal::BadNumber {
                variable: BUDGET_VAR,
                value: budget,
            })?;
        let positive = |variable: &'static str, default: u64| -> Result<u64, Refusal> {
            match set(variable) {
                None => Ok(default),
                Some(value) => value
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|number| *number > 0)
                    .ok_or(Refusal::BadNumber { variable, value }),
            }
        };
        Ok(Self {
            profile_name,
            profile: profile.clone(),
            api_key,
            prices: prices.clone(),
            budget_micro_usd,
            repeats: positive(REPEATS_VAR, DEFAULT_REPEATS as u64)? as usize,
            deadline: Duration::from_secs(positive(DEADLINE_VAR, DEFAULT_DEADLINE_SECS)?),
            out: set(OUT_VAR).map(PathBuf::from),
            task_set: TaskSet::parse(set(TASK_SET_VAR))?,
            slot: set(SLOT_VAR).map(PathBuf::from),
        })
    }

    /// What each task may spend: the cap split equally over `runs`.
    fn share_micro_usd(&self, runs: usize) -> u64 {
        self.budget_micro_usd / runs.max(1) as u64
    }

    /// The harness's models for `runs` runs: the profile's backend, and the
    /// profile alone with `budget-usd` set to one run's share.
    fn models(&self, runs: usize) -> Result<Models, Refusal> {
        let profile = &self.profile;
        let (backend, model) = create_backend(
            &profile.provider,
            self.api_key.clone(),
            Some(&profile.model),
            profile.base_url.as_deref(),
            profile.temperature,
        )
        .map_err(|error| Refusal::Backend(error.to_string()))?;
        let budgeted = AgentProfile {
            budget_usd: Some(self.share_micro_usd(runs) as f64 / 1_000_000.0),
            ..profile.clone()
        };
        Ok(Models {
            backend: Arc::from(backend),
            model,
            provider: profile.provider.clone(),
            api_key: self.api_key.clone(),
            profiles: HashMap::from([(self.profile_name.clone(), budgeted)]),
            profile: Some(self.profile_name.clone()),
            prices: self.prices.clone(),
            deadline: self.deadline,
        })
    }

    /// The profile, provider, and model, never the key.
    fn label(&self) -> String {
        format!(
            "profile `{}` ({}, {})",
            self.profile_name, self.profile.provider, self.profile.model
        )
    }
}

/// The run's spend against its cap.
struct Ledger {
    cap_micro_usd: u64,
    spent_micro_usd: u64,
}

impl Ledger {
    /// Whether another scenario may start: only while the cap is not spent.
    fn may_start(&self) -> bool {
        self.spent_micro_usd < self.cap_micro_usd
    }

    fn charge(&mut self, micro_usd: u64) {
        self.spent_micro_usd = self.spent_micro_usd.saturating_add(micro_usd);
    }
}

/// One scenario run's measured row.
#[derive(Debug, Clone, PartialEq)]
struct LiveRow {
    scenario: &'static str,
    repeat: usize,
    merged: bool,
    mode: &'static str,
    verification: String,
    retries: usize,
    replans: usize,
    /// Fresh top-level tasks submitted after a provider outage.
    resumes: usize,
    /// The workers' model calls, from the task records.
    worker_calls: u64,
    gateway_calls: usize,
    reviews: usize,
    cost: Cost,
    /// What `task stats` says the run's tasks cost: every attempt's usage
    /// summed, so it equals `cost` unless a task's spend was left out.
    recorded_micro_usd: u64,
    /// The dearest single attempt: at most what one task can overrun its
    /// share by, since the budget lets the call that passes it finish.
    dearest_attempt_micro_usd: u64,
    tasks: usize,
    unfinished: usize,
    quality: bool,
    signals: Signals,
    /// The run's `read_file` calls on outlined targets, `path:first-last`.
    outline_ranges: Vec<String>,
    /// The run's failed tasks' messages ([`failure_line`]).
    failures: Vec<String>,
    millis: u128,
}

impl LiveRow {
    fn model_calls(&self) -> u64 {
        self.worker_calls + self.gateway_calls as u64 + self.reviews as u64
    }
}

/// `run`'s row. Model calls come from the task records: a profile's backend
/// is built inside the factory, so nothing outside it can count the calls.
fn live_row(
    name: &'static str,
    quality: bool,
    repeat: usize,
    run: &Run,
    prices: &PriceTable,
) -> LiveRow {
    // WHY the children: a split task's attempts are its sub-tasks'; an
    // unsplit root is its own worker.
    let root = run.summaries.iter().find(|task| task.id == run.root_id);
    let children: Vec<&TaskSummary> = run
        .summaries
        .iter()
        .filter(|task| {
            task.parent_id.is_some() && task.parent_id.as_deref() == root.map(|r| r.id.as_str())
        })
        .collect();
    let workers = if children.is_empty() {
        root.into_iter().collect()
    } else {
        children
    };
    let attempts = workers
        .iter()
        .map(|task| {
            task.timing
                .as_ref()
                .map_or(0, |timing| timing.attempts.len())
        })
        .sum::<usize>();
    let text = &run.text;
    LiveRow {
        scenario: name,
        repeat,
        merged: run.merged,
        mode: plan_mode(text),
        verification: verification_of(text),
        retries: attempts.saturating_sub(run.worker_tasks),
        replans: run.replans,
        resumes: run.resumes,
        worker_calls: run
            .spent
            .iter()
            .map(|usage| u64::from(usage.model_calls))
            .sum(),
        gateway_calls: run
            .spent
            .iter()
            .filter(|usage| usage.gateway_call.is_some() || usage.gateway_tokens > 0)
            .count(),
        reviews: run
            .spent
            .iter()
            .filter(|usage| usage.review_call.is_some() || usage.review_tokens > 0)
            .count(),
        cost: run.cost(prices),
        recorded_micro_usd: TaskStats::from_tasks(&run.summaries).cost.micro_usd,
        dearest_attempt_micro_usd: run
            .spent
            .iter()
            .map(|usage| prices.cost(usage).micro_usd)
            .max()
            .unwrap_or(0),
        tasks: run.summaries.len(),
        unfinished: run.unfinished,
        quality,
        signals: run.signals,
        outline_ranges: run.outline_ranges.clone(),
        failures: run.failures.clone(),
        millis: run.millis,
    }
}

/// A scenario's spread over its repeats.
#[derive(Debug, PartialEq)]
struct Spread {
    scenario: &'static str,
    runs: usize,
    merged: usize,
    modes: BTreeSet<&'static str>,
    retries: (usize, usize),
    replans: (usize, usize),
    model_calls: (u64, u64),
    micro_usd: (u64, u64),
    /// Summed over the repeats: each is a count of rare events.
    signals: Signals,
}

/// The least and the most of `values`; `(0, 0)` for none.
fn range<T: Ord + Copy + Default>(values: impl Iterator<Item = T> + Clone) -> (T, T) {
    (
        values.clone().min().unwrap_or_default(),
        values.max().unwrap_or_default(),
    )
}

/// Each scenario's spread, in the order the rows first name them.
fn spreads(rows: &[LiveRow]) -> Vec<Spread> {
    let mut order: Vec<&'static str> = Vec::new();
    for row in rows {
        if !order.contains(&row.scenario) {
            order.push(row.scenario);
        }
    }
    order
        .into_iter()
        .map(|scenario| {
            let of = rows.iter().filter(move |row| row.scenario == scenario);
            Spread {
                scenario,
                runs: of.clone().count(),
                merged: of.clone().filter(|row| row.merged).count(),
                modes: of.clone().map(|row| row.mode).collect(),
                retries: range(of.clone().map(|row| row.retries)),
                replans: range(of.clone().map(|row| row.replans)),
                model_calls: range(of.clone().map(LiveRow::model_calls)),
                micro_usd: range(of.clone().map(|row| row.cost.micro_usd)),
                signals: total(of),
            }
        })
        .collect()
}

/// Every row's failure messages with how often each came, most first.
fn failure_counts(rows: &[LiveRow]) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for message in rows.iter().flat_map(|row| &row.failures) {
        match counts.iter_mut().find(|(seen, _)| seen == message) {
            Some((_, count)) => *count += 1,
            None => counts.push((message.clone(), 1)),
        }
    }
    // WHY stable: equal counts keep the order they first failed in.
    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    counts
}

/// `rows`' signals summed.
fn total<'a>(rows: impl Iterator<Item = &'a LiveRow>) -> Signals {
    rows.fold(Signals::default(), |sum, row| sum.plus(row.signals))
}

/// `signals` for the scorecard.
fn signals_json(signals: Signals) -> Value {
    json!({
        "push_backs": signals.push_backs,
        "empty_changes": signals.empty_changes,
        "outlined_targets": signals.outlined_targets,
        "outline_reads": signals.outline_reads,
        "outline_lines": signals.outline_lines,
        "outline_lines_again": signals.outline_lines_again,
        "staged_reruns": signals.staged_reruns,
        "budget_warnings": signals.budget_warnings,
        "warned_finished": signals.warned_finished,
        "no_progress_stops": signals.no_progress_stops,
        "budget_refusals": signals.budget_refusals,
    })
}

/// Whether the run's spend stayed within `cap`: each task may overrun its
/// share by the call that passed it, so the cap allows one dearest attempt
/// per task.
fn cap_held(cap_micro_usd: u64, rows: &[LiveRow]) -> bool {
    let spent: u64 = rows.iter().map(|row| row.cost.micro_usd).sum();
    let allowance: u64 = rows
        .iter()
        .map(|row| row.dearest_attempt_micro_usd * row.tasks as u64)
        .sum();
    spent <= cap_micro_usd + allowance
}

/// The scorecard as JSON, for `KOTELI_BENCH_OUT`.
fn scorecard(
    label: &str,
    cap_micro_usd: u64,
    rows: &[LiveRow],
    stopped: bool,
    stats: &TaskStats,
) -> Value {
    let pair = |(low, high): (u64, u64)| json!([low, high]);
    json!({
        "model": label,
        "budget_usd": usd(cap_micro_usd),
        "spent_usd": usd(rows.iter().map(|row| row.cost.micro_usd).sum()),
        "stopped_at_cap": stopped,
        "rows": rows.iter().map(|row| json!({
            "scenario": row.scenario,
            "repeat": row.repeat,
            "outcome": if row.merged { "merged" } else { "not merged" },
            "mode": row.mode,
            "verification": row.verification,
            "retries": row.retries,
            "replans": row.replans,
            "provider_resumes": row.resumes,
            "model_calls": {
                "worker": row.worker_calls,
                "gateway": row.gateway_calls,
                "review": row.reviews,
            },
            "cost_usd": usd(row.cost.micro_usd),
            "unpriced_tokens": row.cost.unpriced_tokens,
            "quality_met": row.quality,
            "signals": signals_json(row.signals),
            "outline_ranges": row.outline_ranges,
            "failures": row.failures,
            "ms": row.millis as u64,
        })).collect::<Vec<_>>(),
        "scenarios": spreads(rows).iter().map(|spread| json!({
            "scenario": spread.scenario,
            "merged": format!("{} of {}", spread.merged, spread.runs),
            "modes": spread.modes,
            "retries": [spread.retries.0, spread.retries.1],
            "replans": [spread.replans.0, spread.replans.1],
            "model_calls": pair(spread.model_calls),
            "cost_usd": [usd(spread.micro_usd.0), usd(spread.micro_usd.1)],
            "signals": signals_json(spread.signals),
        })).collect::<Vec<_>>(),
        "signals": signals_json(total(rows.iter())),
        "failures": failure_counts(rows)
            .into_iter()
            .map(|(message, count)| json!({"message": message, "count": count}))
            .collect::<Vec<_>>(),
        "task_stats": stats,
    })
}

/// Task set 1: the offline scenarios with no planted defect and a human who
/// allows, two independent files first.
fn task_set() -> Vec<Scenario> {
    let mut set: Vec<Scenario> = scenarios()
        .into_iter()
        .filter(|scenario| scenario.defect.is_none() && scenario.human_allows)
        .collect();
    set.sort_by_key(|scenario| scenario.name != "two independent files");
    set
}

fn print_row(row: &LiveRow) {
    println!(
        "| {} | {} | {} | {} | {} | {} | {} | {} | {}/{}/{} | {} | {} | {} | {} |",
        row.scenario,
        row.repeat,
        if row.merged { "merged" } else { "not merged" },
        row.mode,
        row.verification,
        row.retries,
        row.replans,
        row.resumes,
        row.worker_calls,
        row.reviews,
        row.gateway_calls,
        usd(row.cost.micro_usd),
        if row.quality { "yes" } else { "no" },
        row.signals.cell(),
        row.millis
    );
}

fn print_spreads(rows: &[LiveRow], stats: &TaskStats) {
    println!(
        "\n| scenario | merged | modes | retries | re-plans | model calls | cost | signals \
         p/e/o/r/l/a/s/w/f/n/u |"
    );
    println!("|---|---|---|---|---|---|---|---|");
    for spread in spreads(rows) {
        println!(
            "| {} | {} of {} | {} | {}–{} | {}–{} | {}–{} | {}–{} | {} |",
            spread.scenario,
            spread.merged,
            spread.runs,
            spread.modes.into_iter().collect::<Vec<_>>().join(", "),
            spread.retries.0,
            spread.retries.1,
            spread.replans.0,
            spread.replans.1,
            spread.model_calls.0,
            spread.model_calls.1,
            usd(spread.micro_usd.0),
            usd(spread.micro_usd.1),
            spread.signals.cell(),
        );
    }
    println!(
        "\nsignals p/e/o/r/l/a/s/w/f/n/u: push-backs / attempts with no file written / targets shown \
         as an outline / reads of them / lines they asked for / of those, lines asked for \
         again / sub-tasks run again after one staged a target / budget warnings / warned \
         tasks that finished within their budget / no-progress stops / budget refusals: {}",
        total(rows.iter()).cell()
    );
    println!("\nfailed tasks by message:");
    for (message, count) in failure_counts(rows) {
        println!("  {count} × {message}");
    }
    println!("\ntask stats over every task the run made:");
    for line in stats.lines() {
        println!("  {line}");
    }
}

/// The settings from `~/.koteli`, read as the daemon reads them: `.env`
/// into the environment first, then the profiles, then `[prices]`.
fn load() -> Result<LiveConfig, Refusal> {
    let home = config_dir::home().ok_or_else(|| Refusal::Config("no home directory".into()))?;
    let environment = home.join(config_dir::ENV_FILE);
    if environment.exists() {
        // WHY no error text: a parse error quotes the line, which may hold a key.
        dotenvy::from_path_override(&environment).map_err(|_| {
            Refusal::Config(format!("{} could not be parsed", environment.display()))
        })?;
    }
    let profiles = koteli_infrastructure::agent_profiles::load_user_agent_profiles();
    let file = crate::daemon::load_user_daemon_file()
        .map_err(|error| Refusal::Config(error.to_string()))?;
    let prices = crate::daemon::resolve_daemon_config(Default::default(), file, home)
        .map_err(|error| Refusal::Config(error.to_string()))?
        .prices;
    LiveConfig::resolve(|name| std::env::var(name).ok(), &profiles, &prices)
}

/// One delegation a live run makes.
enum Job<'a> {
    Scenario(&'a Scenario),
    Change(&'static history::PastChange),
}

impl Job<'_> {
    fn name(&self) -> &'static str {
        match self {
            Self::Scenario(scenario) => scenario.name,
            Self::Change(change) => change.name,
        }
    }

    /// Run it once on `models`, and whether its quality requirement was
    /// met: a scenario's own check, or a change merged `VERIFIED`.
    async fn run(&self, models: &Models, slot: &Path) -> (Run, bool) {
        match self {
            Self::Scenario(scenario) => {
                let run = harness(scenario, models).await;
                let quality = (scenario.quality)(&run.files);
                (run, quality)
            }
            Self::Change(change) => {
                // WHY a fresh checkout each run: a merged change rewrites
                // the files the next repeat must start from.
                let scratch = tempfile::tempdir().unwrap();
                let checkout = scratch.path().join("checkout");
                history::checkout(
                    &history::koteli_root(),
                    change.commit,
                    change.targets,
                    &checkout,
                )
                .unwrap_or_else(|error| panic!("task set 2: {error}"));
                let workspace = history::workspace(&checkout, &scratch.path().join("store"), slot);
                let run = delegate(workspace, &history::delegation(change), models).await;
                if std::env::var_os("KOTELI_BENCHMARK_REPORTS").is_some() {
                    println!("--- {} ---\n{}", change.name, run.text);
                }
                let quality = run.merged && verification_of(&run.text) == "VERIFIED";
                (run, quality)
            }
        }
    }
}

/// Check out every task set 2 change once, refusing the run if one is not
/// as its fixture says, then build the dependencies into the warm slot
/// before any model call.
fn prepare_history(slot: &Path) -> Result<(), Refusal> {
    let root = history::koteli_root();
    let scratch = tempfile::tempdir().map_err(|error| Refusal::Checkout(error.to_string()))?;
    for change in history::TASK_SET_2 {
        let into = scratch.path().join(change.commit);
        history::checkout(&root, change.commit, change.targets, &into)
            .map_err(Refusal::Checkout)?;
    }
    let first = scratch.path().join(history::TASK_SET_2[0].commit);
    println!("warm-up: building dependencies into {}", slot.display());
    let took = history::warm_up(&first, slot).map_err(Refusal::Checkout)?;
    println!("warm-up: {}s", took.as_secs());
    Ok(())
}

#[tokio::test]
#[ignore = "calls the real model of a ~/.koteli profile and spends up to KOTELI_BENCH_BUDGET_USD"]
async fn orchestration_benchmark_live() {
    let config = load().unwrap_or_else(|refusal| panic!("the live benchmark refused: {refusal}"));
    let scenarios = task_set();
    let set: Vec<Job> = match config.task_set {
        TaskSet::Scenarios => scenarios.iter().map(Job::Scenario).collect(),
        TaskSet::History => history::TASK_SET_2.iter().map(Job::Change).collect(),
    };
    let slot = config
        .slot
        .clone()
        .unwrap_or_else(|| history::koteli_root().join("target").join("bench-slot"));
    if config.task_set == TaskSet::History {
        prepare_history(&slot)
            .unwrap_or_else(|refusal| panic!("the live benchmark refused: {refusal}"));
    }
    let runs = set.len() * config.repeats;
    let models = config
        .models(runs)
        .unwrap_or_else(|refusal| panic!("the live benchmark refused: {refusal}"));
    let label = config.label();
    let cap = config.budget_micro_usd;
    println!(
        "live benchmark: {label} · cap {} · {} scenarios × {} repeats · {} a task · prices {}",
        usd(cap),
        set.len(),
        config.repeats,
        usd(config.share_micro_usd(runs)),
        config.prices.as_of.as_deref().unwrap_or("undated"),
    );
    println!(
        "\n| scenario | repeat | outcome | mode | verification | retries | re-plans | \
         outage resumes | calls w/r/g | cost | quality met | signals p/e/o/r/l/a/s/w/f/n/u | ms |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    let mut ledger = Ledger {
        cap_micro_usd: cap,
        spent_micro_usd: 0,
    };
    let mut rows = Vec::new();
    let mut summaries = Vec::new();
    let mut stopped = false;
    'runs: for repeat in 1..=config.repeats {
        for job in &set {
            if !ledger.may_start() {
                stopped = true;
                break 'runs;
            }
            let (run, quality) = job.run(&models, &slot).await;
            let row = live_row(job.name(), quality, repeat, &run, &config.prices);
            ledger.charge(row.cost.micro_usd);
            print_row(&row);
            summaries.extend(run.summaries);
            rows.push(row);
        }
    }
    let stats = TaskStats::from_tasks(&summaries);
    print_spreads(&rows, &stats);
    println!(
        "\nruns {} of {runs} · spent {} of {}{}",
        rows.len(),
        usd(ledger.spent_micro_usd),
        usd(cap),
        if stopped {
            " · stopped at the cap"
        } else {
            ""
        }
    );
    if let Some(out) = &config.out {
        let card = scorecard(&label, cap, &rows, stopped, &stats);
        std::fs::write(out, serde_json::to_string_pretty(&card).unwrap()).unwrap();
        println!("scorecard written to {}", out.display());
    }

    for row in &rows {
        assert_eq!(
            row.unfinished, 0,
            "{}: a task did not end: {row:?}",
            row.scenario
        );
        assert_eq!(
            row.cost.unpriced_tokens, 0,
            "{}: tokens no price covers: {row:?}",
            row.scenario
        );
        // WHY exact: `cost` sums the usage of every task the harness found;
        // `task stats` costs the same records its own way, so a task the
        // harness left out shows here.
        assert_eq!(
            row.cost.micro_usd, row.recorded_micro_usd,
            "{}: the row's cost is not what the task records say: {row:?}",
            row.scenario
        );
    }
    // WHY the run, not each row: a task whose workers all fail on a
    // provider outage that outlasts the delegation's resumptions records no
    // worker call.
    assert!(
        rows.iter().map(LiveRow::model_calls).sum::<u64>() > 0,
        "no model call was recorded in the whole run"
    );
    assert!(
        cap_held(cap, &rows),
        "spent {} over the cap {} beyond one attempt a task",
        usd(ledger.spent_micro_usd),
        usd(cap)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-live-benchmark-test-key";

    fn profile(provider: &str, api_key: &str) -> AgentProfile {
        AgentProfile {
            consistency: None,
            name: "build".into(),
            description: "build agent".into(),
            provider: provider.into(),
            model: "small-model".into(),
            api_key: api_key.into(),
            // WHY: a provider with no preset, as Mistral is, needs its URL.
            base_url: Some("https://models.example.invalid/v1".into()),
            temperature: None,
            context_window: None,
            prompt: String::new(),
            tool_permissions: delegating_grant(),
            fallback: Vec::new(),
            escalate: None,
            budget_usd: None,
            reasoning: Vec::new(),
            capabilities: Vec::new(),
        }
    }

    fn profiles(provider: &str, api_key: &str) -> HashMap<String, AgentProfile> {
        HashMap::from([("build".into(), profile(provider, api_key))])
    }

    fn priced() -> PriceTable {
        PriceTable {
            as_of: Some("test".into()),
            models: std::collections::BTreeMap::from([(
                "small-model".to_owned(),
                ModelPrice {
                    input: 0.1,
                    output: 0.1,
                    cached_input: None,
                    cache_write: None,
                },
            )]),
        }
    }

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    fn resolved(pairs: &[(&str, &str)]) -> Result<LiveConfig, Refusal> {
        LiveConfig::resolve(env(pairs), &profiles("deepseek", KEY), &priced())
    }

    fn refusal(result: Result<LiveConfig, Refusal>) -> Refusal {
        match result {
            Ok(_) => panic!("the run started"),
            Err(refusal) => refusal,
        }
    }

    #[test]
    fn task_set_1_by_default() {
        let config = resolved(&[(BUDGET_VAR, "1")]).unwrap();
        assert_eq!(config.task_set, TaskSet::Scenarios);
    }

    #[test]
    fn task_set_2_on_request() {
        let config = resolved(&[(BUDGET_VAR, "1"), (TASK_SET_VAR, "2")]).unwrap();
        assert_eq!(config.task_set, TaskSet::History);
    }

    #[test]
    fn task_set_refuses_anything_else() {
        let refused = refusal(resolved(&[(BUDGET_VAR, "1"), (TASK_SET_VAR, "3")]));
        assert_eq!(refused, Refusal::UnknownTaskSet("3".into()));
        assert!(refused.to_string().contains("use 1 or 2"), "{refused}");
    }

    #[test]
    fn refuses_without_the_named_profile() {
        let refused = refusal(LiveConfig::resolve(
            env(&[(BUDGET_VAR, "1")]),
            &HashMap::new(),
            &priced(),
        ));
        assert_eq!(
            refused,
            Refusal::NoProfile {
                name: "build".into(),
                known: Vec::new()
            }
        );
        let named = refusal(resolved(&[(BUDGET_VAR, "1"), (PROFILE_VAR, "fast")]));
        assert_eq!(
            named,
            Refusal::NoProfile {
                name: "fast".into(),
                known: vec!["build".into()]
            }
        );
        assert!(named.to_string().contains("no profile `fast`"), "{named}");
        assert!(named.to_string().contains(PROFILE_VAR), "{named}");
    }

    #[test]
    fn refuses_the_offline_mock_provider() {
        let refused = refusal(LiveConfig::resolve(
            env(&[(BUDGET_VAR, "1")]),
            &profiles("mock", ""),
            &priced(),
        ));
        assert_eq!(
            refused,
            Refusal::NotReal {
                profile: "build".into()
            }
        );
        assert!(
            refused.to_string().contains("needs a real model"),
            "{refused}"
        );
    }

    #[test]
    fn refuses_without_a_key_and_names_where_one_is_read() {
        let refused = refusal(LiveConfig::resolve(
            env(&[(BUDGET_VAR, "1")]),
            &profiles("deepseek", ""),
            &priced(),
        ));
        let Refusal::NoKey { variables, .. } = &refused else {
            panic!("{refused:?}")
        };
        assert!(variables.contains(&"DEEPSEEK_API_KEY".to_owned()));
        assert!(
            refused.to_string().contains("DEEPSEEK_API_KEY"),
            "{refused}"
        );
    }

    #[test]
    fn takes_the_key_from_the_providers_variable() {
        let config = LiveConfig::resolve(
            env(&[(BUDGET_VAR, "1"), ("DEEPSEEK_API_KEY", KEY)]),
            &profiles("deepseek", ""),
            &priced(),
        )
        .map_err(|refusal| refusal.to_string())
        .unwrap();
        assert_eq!(config.api_key.as_deref(), Some(KEY));
    }

    #[test]
    fn refuses_a_model_without_a_price() {
        let refused = refusal(LiveConfig::resolve(
            env(&[(BUDGET_VAR, "1")]),
            &profiles("deepseek", KEY),
            &PriceTable::default(),
        ));
        assert_eq!(
            refused,
            Refusal::NoPrice {
                profile: "build".into(),
                model: "small-model".into()
            }
        );
        assert!(
            refused
                .to_string()
                .contains("[prices.models.\"small-model\"]"),
            "{refused}"
        );
    }

    #[test]
    fn refuses_without_a_positive_budget() {
        assert_eq!(refusal(resolved(&[])), Refusal::NoBudget);
        assert!(Refusal::NoBudget.to_string().contains(BUDGET_VAR));
        for bad in ["0", "-1", "NaN", "inf", "a dollar"] {
            assert_eq!(
                refusal(resolved(&[(BUDGET_VAR, bad)])),
                Refusal::BadNumber {
                    variable: BUDGET_VAR,
                    value: bad.into()
                },
                "{bad}"
            );
        }
    }

    #[test]
    fn reads_repeats_and_the_deadline_with_defaults() {
        let config = resolved(&[(BUDGET_VAR, "0.5")])
            .map_err(|refusal| refusal.to_string())
            .unwrap();
        assert_eq!(config.budget_micro_usd, 500_000);
        assert_eq!(config.repeats, 3);
        assert_eq!(config.deadline, Duration::from_secs(600));
        assert_eq!(config.out, None);
        let config = resolved(&[
            (BUDGET_VAR, "0.5"),
            (REPEATS_VAR, "1"),
            (DEADLINE_VAR, "30"),
            (OUT_VAR, "score.json"),
        ])
        .map_err(|refusal| refusal.to_string())
        .unwrap();
        assert_eq!(
            (config.repeats, config.deadline, config.out),
            (
                1,
                Duration::from_secs(30),
                Some(PathBuf::from("score.json"))
            )
        );
        assert_eq!(
            refusal(resolved(&[(BUDGET_VAR, "0.5"), (REPEATS_VAR, "0")])),
            Refusal::BadNumber {
                variable: REPEATS_VAR,
                value: "0".into()
            }
        );
    }

    #[test]
    fn the_cap_splits_into_one_budget_per_task() {
        let config = resolved(&[(BUDGET_VAR, "1")])
            .map_err(|refusal| refusal.to_string())
            .unwrap();
        assert_eq!(config.share_micro_usd(4), 250_000);
        let models = config
            .models(4)
            .map_err(|refusal| refusal.to_string())
            .unwrap();
        assert_eq!(models.profile.as_deref(), Some("build"));
        assert_eq!(models.profiles.len(), 1);
        assert_eq!(models.profiles["build"].budget_usd, Some(0.25));
        assert_eq!(models.model, "small-model");
        assert_eq!(models.deadline, Duration::from_secs(600));
    }

    #[test]
    fn no_scenario_starts_once_the_cap_is_spent() {
        let mut ledger = Ledger {
            cap_micro_usd: 100,
            spent_micro_usd: 0,
        };
        assert!(ledger.may_start());
        ledger.charge(99);
        assert!(ledger.may_start());
        ledger.charge(1);
        assert!(!ledger.may_start());
    }

    fn row(scenario: &'static str, merged: bool, mode: &'static str, micro_usd: u64) -> LiveRow {
        LiveRow {
            scenario,
            repeat: 1,
            merged,
            mode,
            verification: "VERIFIED".into(),
            retries: usize::from(!merged),
            replans: 0,
            worker_calls: 3,
            gateway_calls: 1,
            reviews: 1,
            resumes: 0,
            cost: Cost {
                micro_usd,
                unpriced_tokens: 0,
            },
            recorded_micro_usd: micro_usd,
            dearest_attempt_micro_usd: micro_usd / 2,
            tasks: 1,
            unfinished: 0,
            quality: merged,
            failures: if merged {
                Vec::new()
            } else {
                vec!["Agent error: Spawn failed: backend think error: 400".into()]
            },
            signals: Signals {
                push_backs: 1,
                empty_changes: usize::from(!merged),
                outlined_targets: 1,
                outline_reads: 2,
                outline_lines: 40,
                outline_lines_again: 20,
                staged_reruns: 0,
                ..Signals::default()
            },
            outline_ranges: vec!["src/large.rs:1-20".into(), "src/large.rs:1-20".into()],
            millis: 10,
        }
    }

    #[test]
    fn spreads_report_n_of_n_the_modes_seen_and_ranges() {
        let rows = [
            row("two", true, "small-multi-agent", 40),
            row("one", true, "single", 10),
            row("two", false, "single", 70),
        ];
        let spreads = spreads(&rows);
        assert_eq!(
            spreads
                .iter()
                .map(|spread| spread.scenario)
                .collect::<Vec<_>>(),
            ["two", "one"]
        );
        assert_eq!(
            spreads[0],
            Spread {
                scenario: "two",
                runs: 2,
                merged: 1,
                modes: BTreeSet::from(["single", "small-multi-agent"]),
                retries: (0, 1),
                replans: (0, 0),
                model_calls: (5, 5),
                micro_usd: (40, 70),
                signals: Signals {
                    push_backs: 2,
                    empty_changes: 1,
                    outlined_targets: 2,
                    outline_reads: 4,
                    outline_lines: 80,
                    outline_lines_again: 40,
                    staged_reruns: 0,
                    ..Signals::default()
                },
            }
        );
    }

    #[test]
    fn the_cap_holds_up_to_one_dearest_attempt_per_task() {
        let rows = [
            row("one", true, "single", 100),
            row("two", true, "single", 100),
        ];
        // Each row may overrun by its dearest attempt, 50.
        assert!(cap_held(100, &rows));
        assert!(!cap_held(99, &rows));
    }

    #[test]
    fn the_scorecard_names_the_model_and_every_metric_but_never_the_key() {
        let config = resolved(&[(BUDGET_VAR, "1")])
            .map_err(|refusal| refusal.to_string())
            .unwrap();
        let label = config.label();
        assert_eq!(label, "profile `build` (deepseek, small-model)");
        let card = scorecard(
            &label,
            config.budget_micro_usd,
            &[row("two", true, "small-multi-agent", 40)],
            false,
            &TaskStats::default(),
        );
        let text = card.to_string();
        assert!(!text.contains(KEY), "{text}");
        assert_eq!(card["model"], label);
        assert_eq!(card["budget_usd"], "$1.000000");
        assert_eq!(card["spent_usd"], "$0.000040");
        assert_eq!(card["stopped_at_cap"], false);
        let row = &card["rows"][0];
        for field in [
            "scenario",
            "repeat",
            "outcome",
            "mode",
            "verification",
            "retries",
            "replans",
            "provider_resumes",
            "model_calls",
            "cost_usd",
            "unpriced_tokens",
            "quality_met",
            "signals",
            "outline_ranges",
            "failures",
            "ms",
        ] {
            assert!(!row[field].is_null(), "{field} missing: {row}");
        }
        assert_eq!(row["outcome"], "merged");
        assert_eq!(
            row["model_calls"],
            json!({"worker": 3, "gateway": 1, "review": 1})
        );
        assert_eq!(
            row["signals"],
            json!({"push_backs": 1, "empty_changes": 0, "outlined_targets": 1,
                "outline_reads": 2, "outline_lines": 40, "outline_lines_again": 20,
                "staged_reruns": 0, "budget_warnings": 0,
                "warned_finished": 0, "no_progress_stops": 0, "budget_refusals": 0})
        );
        assert_eq!(
            row["outline_ranges"],
            json!(["src/large.rs:1-20", "src/large.rs:1-20"])
        );
        assert_eq!(card["scenarios"][0]["merged"], "1 of 1");
        assert_eq!(card["scenarios"][0]["signals"], row["signals"]);
        assert_eq!(card["signals"], row["signals"]);
        assert_eq!(row["failures"], json!([]));
    }

    #[test]
    fn the_scorecard_groups_failures_by_message_most_first() {
        let rows = [
            row("one", false, "single", 10),
            row("two", false, "single", 10),
            LiveRow {
                failures: vec!["provider: 429".into()],
                ..row("two", false, "single", 10)
            },
        ];
        assert_eq!(
            failure_counts(&rows),
            [
                (
                    "Agent error: Spawn failed: backend think error: 400".to_owned(),
                    2
                ),
                ("provider: 429".to_owned(), 1),
            ]
        );
        let card = scorecard("m", 1, &rows, false, &TaskStats::default());
        assert_eq!(
            card["failures"],
            json!([
                {"message": "Agent error: Spawn failed: backend think error: 400", "count": 2},
                {"message": "provider: 429", "count": 1},
            ])
        );
        assert!(!card["task_stats"].is_null());
    }
}
