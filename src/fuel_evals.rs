//! Live, paid evals of the meal parser against known meals (`tests/fuel_evals/`).
//!
//! Run with `OPENAI_API_KEY=… cargo test fuel_evals -- --ignored --nocapture`.
//! Optional: `SVAROG_FUEL_EVAL_MAX_USD` (default 0.45, the run stops sending once reached),
//! `SVAROG_FUEL_EVAL_FILTER` (case-id substrings, comma-separated),
//! `SVAROG_FUEL_EVAL_CONCURRENCY` (default 6), `SVAROG_FUEL_EVAL_PRICE_INPUT_PER_M` /
//! `_OUTPUT_PER_M` (USD per million tokens, default 0.15 / 0.50).
//!
//! Scoring is set retrieval (see `tests/fuel_evals/README.md`): meal, item and kcal-weighted
//! item precision/recall/F1. The kcal-weighted F1 is the primary score.

use super::*;
use crate::models::RecommenderTokenProvider;
use chrono::NaiveDateTime;
use std::collections::BTreeSet;
use std::sync::atomic::AtomicUsize;
use std::sync::Mutex;
use tempfile::tempdir;

/// Gates for a full run. Measured baseline before the fixes is in the PR description.
const MIN_KCAL_F1: f64 = 0.80;
const MIN_MEAL_F1: f64 = 0.95;
const MEAL_WINDOW_MINUTES: i64 = 15;
const NAME_MATCH: f64 = 0.5;

#[derive(Debug, Deserialize)]
struct CaseFile {
    cases: Vec<Case>,
}

#[derive(Debug, Clone, Deserialize)]
struct Case {
    id: String,
    input: String,
    now: String,
    truth_meals: Vec<TruthMeal>,
    #[serde(default)]
    images: Vec<CaseImage>,
    /// Saved food rules in place before the input is parsed.
    #[serde(default)]
    #[allow(dead_code)] // read once saved rules exist
    stored_rules: Vec<(String, String)>,
    #[serde(default)]
    rule_only: bool,
    #[serde(default)]
    not_logged: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct TruthMeal {
    time: String,
    #[serde(default)]
    date: Option<String>,
    items: Vec<(String, f64)>,
}

#[derive(Debug, Clone, Deserialize)]
struct CaseImage {
    file: String,
}

#[derive(Debug, Clone)]
struct Meal {
    at: NaiveDateTime,
    items: Vec<(String, f64)>,
}

impl Meal {
    fn kcal(&self) -> f64 {
        self.items.iter().map(|(_, k)| k).sum()
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
struct Counts {
    tp: f64,
    fp: f64,
    fn_: f64,
}

impl Counts {
    fn add(&mut self, other: Counts) {
        self.tp += other.tp;
        self.fp += other.fp;
        self.fn_ += other.fn_;
    }
    fn precision(&self) -> f64 {
        if self.tp + self.fp > 0.0 {
            self.tp / (self.tp + self.fp)
        } else {
            1.0
        }
    }
    fn recall(&self) -> f64 {
        if self.tp + self.fn_ > 0.0 {
            self.tp / (self.tp + self.fn_)
        } else {
            1.0
        }
    }
    fn f1(&self) -> f64 {
        let (p, r) = (self.precision(), self.recall());
        if p + r > 0.0 {
            2.0 * p * r / (p + r)
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
struct Score {
    meals: Counts,
    items: Counts,
    kcal: Counts,
    truth_kcal: f64,
    logged_kcal: f64,
}

const STOP: [&str; 22] = [
    "with", "and", "the", "raw", "cooked", "boiled", "fresh", "plain", "slice", "slices", "piece",
    "pieces", "brewed", "steamed", "stewed", "grilled", "fried", "served", "from", "photo",
    "large", "medium",
];

fn synonym(word: &str) -> &str {
    match word {
        "espresso" | "americano" | "latte" | "cappuccino" => "coffee",
        "pelmeni" | "dumpling" | "dumplings" => "dumpling",
        "orzo" => "risoni",
        "yoghurt" => "yogurt",
        "whey" | "shake" => "protein",
        other => other,
    }
}

fn tokens(name: &str) -> BTreeSet<String> {
    name.to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| w.chars().count() > 2)
        .map(|w| {
            let w = if w.ends_with('s') && !w.ends_with("ss") && w.chars().count() > 3 {
                &w[..w.len() - 1]
            } else {
                w
            };
            synonym(w).to_string()
        })
        .filter(|w| !STOP.contains(&w.as_str()))
        .collect()
}

fn bigram_dice(a: &str, b: &str) -> f64 {
    let grams = |s: &str| -> Vec<(char, char)> {
        let chars: Vec<char> = s.to_lowercase().chars().collect();
        chars.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let (ga, gb) = (grams(a), grams(b));
    if ga.is_empty() || gb.is_empty() {
        return 0.0;
    }
    let mut pool = gb.clone();
    let mut hits = 0usize;
    for g in &ga {
        if let Some(i) = pool.iter().position(|x| x == g) {
            pool.swap_remove(i);
            hits += 1;
        }
    }
    2.0 * hits as f64 / (ga.len() + gb.len()) as f64
}

/// Name similarity; a truth name may list alternatives ("eggs|яйца").
fn name_match(truth: &str, logged: &str) -> f64 {
    truth
        .split('|')
        .map(|alt| {
            let (ta, tb) = (tokens(alt), tokens(logged));
            let overlap = if ta.is_empty() || tb.is_empty() {
                0.0
            } else {
                ta.intersection(&tb).count() as f64 / ta.len().min(tb.len()) as f64
            };
            overlap.max(bigram_dice(alt, logged) * 0.8)
        })
        .fold(0.0, f64::max)
}

fn score(truth: &[Meal], logged: &[Meal]) -> Score {
    let mut pairs: Vec<(i64, usize, usize)> = truth
        .iter()
        .enumerate()
        .flat_map(|(i, t)| {
            logged
                .iter()
                .enumerate()
                .map(move |(j, l)| ((t.at - l.at).num_minutes().abs(), i, j))
        })
        .collect();
    pairs.sort();
    let (mut used_t, mut used_l, mut meal_pairs) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
    for (minutes, i, j) in pairs {
        if minutes > MEAL_WINDOW_MINUTES || used_t.contains(&i) || used_l.contains(&j) {
            continue;
        }
        used_t.insert(i);
        used_l.insert(j);
        meal_pairs.push((i, j));
    }
    let mut s = Score {
        meals: Counts {
            tp: meal_pairs.len() as f64,
            fp: (logged.len() - meal_pairs.len()) as f64,
            fn_: (truth.len() - meal_pairs.len()) as f64,
        },
        truth_kcal: truth.iter().map(Meal::kcal).sum(),
        logged_kcal: logged.iter().map(Meal::kcal).sum(),
        ..Score::default()
    };
    for &(i, j) in &meal_pairs {
        let (t, l) = (&truth[i], &logged[j]);
        let mut item_pairs: Vec<(f64, usize, usize)> = t
            .items
            .iter()
            .enumerate()
            .flat_map(|(a, ti)| {
                l.items
                    .iter()
                    .enumerate()
                    .map(move |(b, li)| (name_match(&ti.0, &li.0), a, b))
            })
            .collect();
        item_pairs.sort_by(|x, y| y.0.total_cmp(&x.0));
        // One-to-one first; then a leftover truth item may join a logged item that names it too
        // ("coffee with 50 ml milk" logged as one item covers truth coffee and milk). Each logged
        // item's kcal is compared with the sum of the truth items it covers.
        let mut covers: Vec<Vec<usize>> = vec![Vec::new(); l.items.len()];
        let mut mt = BTreeSet::new();
        for &(sim, a, b) in &item_pairs {
            if sim < NAME_MATCH || mt.contains(&a) || !covers[b].is_empty() {
                continue;
            }
            mt.insert(a);
            covers[b].push(a);
        }
        for &(sim, a, b) in &item_pairs {
            if sim >= NAME_MATCH && !mt.contains(&a) && !covers[b].is_empty() {
                mt.insert(a);
                covers[b].push(a);
            }
        }
        for (b, truth_items) in covers.iter().enumerate() {
            let lk = l.items[b].1;
            if truth_items.is_empty() {
                s.items.fp += 1.0;
                s.kcal.fp += lk;
                continue;
            }
            let tk: f64 = truth_items.iter().map(|&a| t.items[a].1).sum();
            let both = tk.min(lk);
            s.kcal.tp += both;
            s.kcal.fn_ += tk - both;
            s.kcal.fp += lk - both;
            s.items.tp += truth_items.len() as f64;
        }
        for (a, item) in t.items.iter().enumerate() {
            if !mt.contains(&a) {
                s.items.fn_ += 1.0;
                s.kcal.fn_ += item.1;
            }
        }
    }
    for (i, t) in truth.iter().enumerate() {
        if !used_t.contains(&i) {
            s.items.fn_ += t.items.len() as f64;
            s.kcal.fn_ += t.kcal();
        }
    }
    for (j, l) in logged.iter().enumerate() {
        if !used_l.contains(&j) {
            s.items.fp += l.items.len() as f64;
            s.kcal.fp += l.kcal();
        }
    }
    s
}

#[derive(Debug, Serialize)]
struct CaseResult {
    id: String,
    score: Score,
    rule_violation: Option<String>,
    error: Option<String>,
    skipped: bool,
    cost_usd: f64,
    logged: Vec<(String, Vec<(String, f64)>)>,
}

fn env_f64(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn eval_config() -> Config {
    let mut config = Config::default();
    config.recommender.backend = RecommenderBackend::OpenaiEnv;
    config.recommender.local_fallback = false;
    config.recommender.show_llm_failures = true;
    config.recommender.timeout_ms = 300_000;
    config
}

fn case_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fuel_evals")
}

fn truth_meals(case: &Case, now: NaiveDateTime) -> Result<Vec<Meal>> {
    case.truth_meals
        .iter()
        .map(|m| {
            let date = match &m.date {
                Some(d) => NaiveDate::parse_from_str(d, "%Y-%m-%d")?,
                None => now.date(),
            };
            Ok(Meal {
                at: date.and_time(parse_meal_time(&m.time)?),
                items: m.items.clone(),
            })
        })
        .collect()
}

type CaseRun = (Result<(Vec<Meal>, Vec<TimedFuelEvent>)>, f64);

/// Runs one case; the cost is returned even when parsing failed.
fn run_case(case: &Case) -> Result<CaseRun> {
    let root = tempdir()?;
    let paths = Paths::from_root(root.path().join("svarog"));
    let store = Store::open(&root.path().join("eval.sqlite3"))?;
    let config = eval_config();
    let now_naive = NaiveDateTime::parse_from_str(&case.now, "%Y-%m-%dT%H:%M")?;
    let now = Local
        .from_local_datetime(&now_naive)
        .earliest()
        .context("case time")?;
    let images: Vec<PathBuf> = case
        .images
        .iter()
        .map(|i| case_dir().join("images").join(&i.file))
        .collect();
    let outcome = parse_fuel_with_images_at(
        &store,
        &config,
        &paths,
        &case.input,
        &images,
        Arc::new(AtomicBool::new(false)),
        now,
    );
    let usage = store
        .recommender_token_usage_summary_for(RecommenderTokenProvider::OpenAi)?
        .today;
    let cost = usage.input_tokens as f64 / 1e6
        * env_f64("SVAROG_FUEL_EVAL_PRICE_INPUT_PER_M", 0.15)
        + usage.output_tokens as f64 / 1e6 * env_f64("SVAROG_FUEL_EVAL_PRICE_OUTPUT_PER_M", 0.50);
    let events = match outcome {
        Ok(outcome) => outcome.events,
        // Nothing logged is the right outcome for a rule-only message.
        Err(_) if case.rule_only => Vec::new(),
        Err(error) => return Ok((Err(error), cost)),
    };
    let meals = events
        .iter()
        .map(|e| Meal {
            at: e.consumed_at.with_timezone(&Local).naive_local(),
            items: e
                .parsed
                .items
                .iter()
                .map(|i| (i.name.clone(), i.nutrition.calories))
                .collect(),
        })
        .collect();
    Ok((Ok((meals, events)), cost))
}

#[test]
#[ignore = "live OpenAI eval; costs money (capped by SVAROG_FUEL_EVAL_MAX_USD)"]
fn fuel_evals() {
    assert!(
        std::env::var("OPENAI_API_KEY").is_ok(),
        "OPENAI_API_KEY is required for fuel evals"
    );
    let file: CaseFile =
        serde_json::from_str(&fs::read_to_string(case_dir().join("cases.json")).unwrap()).unwrap();
    let filters: Vec<String> = std::env::var("SVAROG_FUEL_EVAL_FILTER")
        .ok()
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let cases: Vec<Case> = file
        .cases
        .into_iter()
        .filter(|c| filters.is_empty() || filters.iter().any(|f| c.id.contains(f)))
        .collect();
    let max_usd = env_f64("SVAROG_FUEL_EVAL_MAX_USD", 0.45);
    let workers = (env_f64("SVAROG_FUEL_EVAL_CONCURRENCY", 6.0) as usize).max(1);
    let spent = Mutex::new(0.0f64);
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::<CaseResult>::new());

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::SeqCst);
                let Some(case) = cases.get(index) else { break };
                if *spent.lock().unwrap() >= max_usd {
                    results.lock().unwrap().push(CaseResult {
                        id: case.id.clone(),
                        score: Score::default(),
                        rule_violation: None,
                        error: Some(format!("skipped: budget ${max_usd:.2} reached")),
                        skipped: true,
                        cost_usd: 0.0,
                        logged: Vec::new(),
                    });
                    continue;
                }
                let now = NaiveDateTime::parse_from_str(&case.now, "%Y-%m-%dT%H:%M").unwrap();
                let truth = truth_meals(case, now).unwrap();
                let (outcome, cost) = run_case(case).unwrap_or_else(|error| (Err(error), 0.0));
                let result = match outcome {
                    Ok((meals, events)) => {
                        *spent.lock().unwrap() += cost;
                        let mut violation = None;
                        if case.rule_only && !meals.is_empty() {
                            violation = Some("a rule-only message was logged as food".to_string());
                        }
                        for phrase in &case.not_logged {
                            let p = phrase.to_lowercase();
                            if events.iter().any(|e| {
                                e.source_text.to_lowercase().contains(&p)
                                    || e.parsed
                                        .items
                                        .iter()
                                        .any(|i| i.name.to_lowercase().contains(&p))
                            }) {
                                violation = Some(format!("'{phrase}' was logged as food"));
                            }
                        }
                        CaseResult {
                            id: case.id.clone(),
                            score: score(&truth, &meals),
                            rule_violation: violation,
                            error: None,
                            skipped: false,
                            cost_usd: cost,
                            logged: meals
                                .iter()
                                .map(|m| (m.at.format("%m-%d %H:%M").to_string(), m.items.clone()))
                                .collect(),
                        }
                    }
                    Err(error) => {
                        *spent.lock().unwrap() += cost;
                        CaseResult {
                            id: case.id.clone(),
                            score: score(&truth, &[]),
                            rule_violation: None,
                            error: Some(format!("{error:#}").chars().take(300).collect()),
                            skipped: false,
                            cost_usd: cost,
                            logged: Vec::new(),
                        }
                    }
                };
                results.lock().unwrap().push(result);
            });
        }
    });

    let mut results = results.into_inner().unwrap();
    results.sort_by(|a, b| a.id.cmp(&b.id));
    let (mut meals, mut items, mut kcal) =
        (Counts::default(), Counts::default(), Counts::default());
    let (mut truth_kcal, mut logged_kcal) = (0.0, 0.0);
    println!(
        "\n{:<26} {:>6} {:>6} {:>6}  {:>6}  note",
        "case", "meal", "item", "kcal", "$"
    );
    for r in &results {
        meals.add(r.score.meals);
        items.add(r.score.items);
        kcal.add(r.score.kcal);
        truth_kcal += r.score.truth_kcal;
        logged_kcal += r.score.logged_kcal;
        println!(
            "{:<26} {:>6.2} {:>6.2} {:>6.2}  {:>6.4}  {}",
            r.id,
            r.score.meals.f1(),
            r.score.items.f1(),
            r.score.kcal.f1(),
            r.cost_usd,
            r.error
                .clone()
                .or(r.rule_violation.clone())
                .unwrap_or_default()
        );
    }
    let spent = *spent.lock().unwrap();
    let violations = results
        .iter()
        .filter(|r| r.rule_violation.is_some())
        .count();
    let skipped = results.iter().filter(|r| r.skipped).count();
    let errors = results
        .iter()
        .filter(|r| r.error.is_some() && !r.skipped)
        .count();
    let bias = if truth_kcal > 0.0 {
        (logged_kcal - truth_kcal) / truth_kcal
    } else {
        0.0
    };
    println!(
        "\nmeals P/R/F1 {:.2}/{:.2}/{:.2} | items {:.2}/{:.2}/{:.2} | kcal {:.2}/{:.2}/{:.2} (primary) | bias {:+.1}% | \
         rule violations {violations} | errors {errors} | skipped {skipped} | ~${spent:.3}",
        meals.precision(), meals.recall(), meals.f1(), items.precision(), items.recall(), items.f1(),
        kcal.precision(), kcal.recall(), kcal.f1(), bias * 100.0
    );
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/evals");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("fuel-{}.json", Utc::now().format("%Y%m%dT%H%M%SZ")));
    let report = json!({
        "summary": {"meal_f1": meals.f1(), "item_f1": items.f1(), "kcal_f1": kcal.f1(), "kcal_precision": kcal.precision(),
                    "kcal_recall": kcal.recall(), "bias": bias, "rule_violations": violations, "errors": errors,
                    "skipped": skipped, "cost_usd": spent},
        "results": results,
    });
    fs::write(&path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!("report: {}", path.display());

    assert_eq!(skipped, 0, "budget reached before all cases ran");
    assert_eq!(violations, 0, "rule lines were logged as food");
    assert!(
        kcal.f1() >= MIN_KCAL_F1,
        "kcal-weighted F1 {:.2} < {MIN_KCAL_F1}",
        kcal.f1()
    );
    assert!(
        meals.f1() >= MIN_MEAL_F1,
        "meal F1 {:.2} < {MIN_MEAL_F1}",
        meals.f1()
    );
}

#[cfg(test)]
mod metric_tests {
    use super::*;

    fn meal(hhmm: &str, items: &[(&str, f64)]) -> Meal {
        Meal {
            at: NaiveDate::from_ymd_opt(2026, 11, 28)
                .unwrap()
                .and_time(parse_meal_time(hhmm).unwrap()),
            items: items.iter().map(|(n, k)| (n.to_string(), *k)).collect(),
        }
    }

    #[test]
    fn perfect_log_scores_one() {
        let truth = [meal("08:00", &[("eggs", 150.0), ("toast", 70.0)])];
        let s = score(
            &truth,
            &[meal(
                "08:05",
                &[("2 fried eggs", 150.0), ("whole wheat toast", 70.0)],
            )],
        );
        assert_eq!((s.meals.f1(), s.items.f1(), s.kcal.f1()), (1.0, 1.0, 1.0));
    }

    #[test]
    fn phantom_meal_costs_precision_not_recall() {
        let truth = [meal("11:56", &[("coffee", 2.0), ("milk", 50.0)])];
        let s = score(
            &truth,
            &[
                meal("11:56", &[("coffee", 2.0), ("milk", 50.0)]),
                meal("02:30", &[("pelmeni", 575.0)]),
            ],
        );
        assert_eq!((s.meals.recall(), s.meals.precision()), (1.0, 0.5));
        assert!(s.kcal.precision() < 0.1 && s.kcal.recall() == 1.0);
    }

    #[test]
    fn kcal_weighting_cares_about_big_items() {
        let truth = [meal("20:00", &[("pelmeni", 800.0), ("cucumber", 3.0)])];
        let missing_cucumber = score(&truth, &[meal("20:00", &[("pelmeni", 800.0)])]);
        let missing_pelmeni = score(&truth, &[meal("20:00", &[("cucumber", 3.0)])]);
        assert_eq!(missing_cucumber.items.f1(), missing_pelmeni.items.f1());
        assert!(missing_cucumber.kcal.f1() > 0.99 && missing_pelmeni.kcal.f1() < 0.01);
    }

    #[test]
    fn one_logged_item_can_cover_several_truth_items() {
        let truth = [meal("09:00", &[("coffee", 2.0), ("milk", 50.0)])];
        let s = score(
            &truth,
            &[meal("09:00", &[("coffee with 50 ml milk", 52.0)])],
        );
        assert_eq!((s.items.f1(), s.kcal.f1()), (1.0, 1.0));
    }

    #[test]
    fn alternatives_match_other_languages() {
        assert!(name_match("eggs|яйца", "Яйца всмятку") >= NAME_MATCH);
        assert!(name_match("coffee", "Espresso") >= NAME_MATCH);
        assert!(name_match("coffee", "Banana") < NAME_MATCH);
    }

    #[test]
    fn every_case_is_well_formed() {
        let file: CaseFile =
            serde_json::from_str(&fs::read_to_string(case_dir().join("cases.json")).unwrap())
                .unwrap();
        let mut ids = BTreeSet::new();
        for case in &file.cases {
            assert!(ids.insert(case.id.clone()), "duplicate case id {}", case.id);
            let now = NaiveDateTime::parse_from_str(&case.now, "%Y-%m-%dT%H:%M").unwrap();
            assert!(truth_meals(case, now).is_ok(), "bad truth in {}", case.id);
            for image in &case.images {
                assert!(
                    case_dir().join("images").join(&image.file).exists(),
                    "missing image {}",
                    image.file
                );
            }
        }
        assert!(file.cases.len() >= 40);
    }
}
