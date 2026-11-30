# Fuel meal-tracking evals

Live, paid evals of the meal parser (`src/fuel.rs`) against known meals. They never run in plain `cargo test`.

```sh
OPENAI_API_KEY=… cargo test fuel_evals -- --ignored --nocapture
```

Optional environment:

| Variable | Default | Meaning |
|---|---|---|
| `SVAROG_FUEL_EVAL_MAX_USD` | `0.45` | Stop sending requests once the run's estimated spend reaches this. |
| `SVAROG_FUEL_EVAL_FILTER` | all | Comma-separated substrings of case ids. |
| `SVAROG_FUEL_EVAL_CONCURRENCY` | `6` | Cases run in parallel. |
| `SVAROG_FUEL_EVAL_PRICE_INPUT_PER_M` / `_OUTPUT_PER_M` | `0.15` / `0.50` | USD per million tokens used for the estimate. |

## Cases

`cases.json` holds the inputs and what was really eaten. Expectations were written before the first run.
Each case has `input`, `now` (local time), `truth_meals` (`time`, optional `date`, `items` as `[name, kcal]`), and optionally:
`images` (`file`, `taken_at`), `stored_rules` (saved food rules applied before parsing), `rule_only` (nothing may be logged), and
`not_logged` (phrases that must not become items).

## Metrics

Each run is scored as set retrieval with precision, recall and F1 at three levels, micro-averaged over the cases:
- **meals:** a true and a logged meal match when they are at most 15 minutes apart;
- **items:** within matched meals, items match by name;
- **kcal-weighted items (primary):** like items, but each item counts by its calories, so missing 800 g of pelmeni costs far
  more than missing a cucumber. Precision below recall means over-logging; recall below precision means missed food.

The run fails if kcal-weighted F1 or meal F1 is below the thresholds in `src/fuel_evals.rs`, or if a rule line is logged as food.
A JSON report is written to `target/evals/fuel-<timestamp>.json`.

## Images

`images/` holds photos from [Nutrition5k](https://github.com/google-research-datasets/Nutrition5k) (Google Research,
CC BY 4.0), resized and stamped with EXIF times for these cases. Their kcal come from the dataset's measured ingredients.
Never add personal photos here.
