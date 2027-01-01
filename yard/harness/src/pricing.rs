//! Cost for a run whose harness reported none, from its token counts and a
//! price per model.
//!
//! Prices are standard short-context API rates, per million tokens, from:
//! - https://developers.openai.com/api/docs/models/gpt-6-luna
//! - https://developers.openai.com/api/docs/models/gpt-6.1-terra
//! - https://developers.openai.com/api/docs/models/gpt-6.1-sol
//! - https://developers.openai.com/api/docs/models/gpt-6.3-astra
//! - https://opencode.ai/inference/go/v1/models
//! - https://platform.claude.com/docs/en/about-claude/pricing
//! - https://aistudio.google.com/docs/pricing
//!
//! Cache writes use the short retention rate. Usage totals lack the per-call
//! context, time and retention needed for variable rates, so these are estimates.

use crate::Usage;

/// US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Price {
    pub(crate) input: f64,
    pub(crate) output: f64,
    pub(crate) cache_read: f64,
    pub(crate) cache_write: f64,
}

const PRICES: &[(&str, Price)] = &[
    (
        "gpt-6-luna",
        Price {
            input: 0.1,
            output: 0.5,
            cache_read: 0.01,
            cache_write: 0.125,
        },
    ),
    (
        "gpt-6.1-terra",
        Price {
            input: 1.0,
            output: 5.0,
            cache_read: 0.05,
            cache_write: 1.25,
        },
    ),
    (
        "gpt-6.1-sol",
        Price {
            input: 2.0,
            output: 10.0,
            cache_read: 0.1,
            cache_write: 2.5,
        },
    ),
    (
        "gpt-6.3-astra",
        Price {
            input: 8.0,
            output: 40.0,
            cache_read: 0.4,
            cache_write: 10.0,
        },
    ),
    (
        "opencode-go/gpt-6-luna",
        Price {
            input: 0.1,
            output: 0.5,
            cache_read: 0.01,
            cache_write: 0.125,
        },
    ),
    // OpenCode publishes no cache-write price for these two. Nonzero writes
    // are rejected in `cost`, rather than silently priced at zero.
    (
        "opencode-go/deepseek-v4.1-flash",
        Price {
            input: 0.15,
            output: 0.6,
            cache_read: 0.003,
            cache_write: 0.0,
        },
    ),
    (
        "opencode-go/glm-5.3-flash",
        Price {
            input: 0.15,
            output: 0.5,
            cache_read: 0.03,
            cache_write: 0.0,
        },
    ),
    (
        "claude-opus-5-6",
        Price {
            input: 4.0,
            output: 20.0,
            cache_read: 0.2,
            cache_write: 5.0,
        },
    ),
    (
        "claude-sonnet-5-6",
        Price {
            input: 2.0,
            output: 10.0,
            cache_read: 0.1,
            cache_write: 2.5,
        },
    ),
    (
        "claude-haiku-5-5",
        Price {
            input: 0.1,
            output: 0.5,
            cache_read: 0.01,
            cache_write: 0.125,
        },
    ),
    (
        "claude-opus-5-5",
        Price {
            input: 4.0,
            output: 20.0,
            cache_read: 0.2,
            cache_write: 5.0,
        },
    ),
    (
        "claude-sonnet-5-5",
        Price {
            input: 2.0,
            output: 10.0,
            cache_read: 0.2,
            cache_write: 2.5,
        },
    ),
    (
        "claude-fable-5-1",
        Price {
            input: 10.0,
            output: 50.0,
            cache_read: 0.25,
            cache_write: 12.5,
        },
    ),
    // Google charges no extra for cache writes today, so these are 0.0 and
    // a nonzero write is rejected in `cost`. From 12 January 2027 Google
    // charges 1.25 times the input price for writes on Gemini 4 models; that
    // rate is not used here. Antigravity reports no cache writes.
    (
        "gemini-4-neon",
        Price {
            input: 3.0,
            output: 15.0,
            cache_read: 0.15,
            cache_write: 0.0,
        },
    ),
    (
        "gemini-helium",
        Price {
            input: 1.5,
            output: 7.5,
            cache_read: 0.075,
            cache_write: 0.0,
        },
    ),
];

/// Antigravity's effort-suffixed model IDs, with the suffixes each accepts.
/// Each takes the rate of its base model in `PRICES`.
const ANTIGRAVITY_EFFORTS: &[(&str, &[&str])] = &[
    ("claude-opus-5-5", &["-low", "-medium", "-high"]),
    ("claude-sonnet-5-5", &["-low", "-medium", "-high"]),
    ("gemini-4-neon", &["-low", "-medium", "-high", "-xhigh"]),
    ("gemini-helium", &["-low", "-medium", "-high", "-xhigh"]),
];

/// The price of a model by its exact name. None for a model with no price.
pub(crate) fn price(model: &str) -> Option<Price> {
    let model = model.split(':').next().unwrap_or(model);
    let model = model.strip_prefix("fiber/").unwrap_or(model);
    let model = model.strip_prefix("codex/").unwrap_or(model);
    // Pi's OpenAI provider uses the same published OpenAI rates above.
    let model = model.strip_prefix("openai/").unwrap_or(model);
    // Antigravity's effort-suffixed IDs use the same published model rates.
    for (base, efforts) in ANTIGRAVITY_EFFORTS {
        if model
            .strip_prefix(base)
            .is_some_and(|suffix| efforts.contains(&suffix))
        {
            return PRICES.iter().find(|(m, _)| *m == *base).map(|(_, p)| *p);
        }
    }
    PRICES.iter().find(|(m, _)| *m == model).map(|(_, p)| *p)
}

/// The estimated cost of `usage` on `model`; None when the model has no price.
pub fn cost(model: &str, usage: &Usage) -> Option<f64> {
    let p = price(model)?;
    if usage.cache_write != 0 && p.cache_write == 0.0 {
        return None;
    }
    Some(
        (usage.input as f64 * p.input
            + usage.output as f64 * p.output
            + usage.cache_read as f64 * p.cache_read
            + usage.cache_write as f64 * p.cache_write)
            / 1e6,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn million(field: fn(&mut Usage) -> &mut u64) -> Usage {
        let mut u = Usage::default();
        *field(&mut u) = 1_000_000;
        u
    }

    #[test]
    fn antigravity_effort_models_are_priced_and_unknown_suffixes_are_not() {
        assert_eq!(price("claude-opus-5-5-high"), price("claude-opus-5-5"));
        assert_eq!(
            price("claude-sonnet-5-5-medium"),
            price("claude-sonnet-5-5")
        );
        for suffix in ["-low", "-medium", "-high", "-xhigh"] {
            for base in ["gemini-4-neon", "gemini-helium"] {
                assert_eq!(
                    price(&format!("{base}{suffix}")),
                    price(base),
                    "{base}{suffix}"
                );
            }
        }
        assert_eq!(price("claude-opus-5-5-unknown"), None);
        assert_eq!(price("gemini-4-neon-unknown"), None);
    }

    #[test]
    fn antigravity_gemini_models_are_priced_per_million() {
        // Rates from the ticket's price table, per million tokens.
        assert_eq!(
            cost("gemini-4-neon-low", &million(|u| &mut u.input)),
            Some(3.0)
        );
        assert_eq!(
            cost("gemini-4-neon-low", &million(|u| &mut u.output)),
            Some(15.0)
        );
        assert_eq!(
            cost("gemini-4-neon-low", &million(|u| &mut u.cache_read)),
            Some(0.15)
        );
        assert_eq!(
            cost("gemini-helium-xhigh", &million(|u| &mut u.input)),
            Some(1.5)
        );
        assert_eq!(
            cost("gemini-helium-xhigh", &million(|u| &mut u.output)),
            Some(7.5)
        );
        assert_eq!(
            cost("gemini-helium-xhigh", &million(|u| &mut u.cache_read)),
            Some(0.075)
        );
    }

    #[test]
    fn each_count_is_priced_per_million() {
        let m = "claude-sonnet-5-5";
        assert_eq!(cost(m, &million(|u| &mut u.input)), Some(2.0));
        assert_eq!(cost(m, &million(|u| &mut u.output)), Some(10.0));
        assert_eq!(cost(m, &million(|u| &mut u.cache_read)), Some(0.2));
        assert_eq!(cost(m, &million(|u| &mut u.cache_write)), Some(2.5));
    }

    #[test]
    fn lost_fiber_model_with_tokens_has_estimated_cost() {
        let usage = million(|u| &mut u.input);
        assert!(
            cost("gpt-6.1-terra", &usage).is_some(),
            "priced usage must have a cost"
        );
    }

    #[test]
    fn required_models_and_effort_suffixes_have_prices() {
        for model in [
            "fiber/codex/gpt-6-luna",
            "fiber/codex/gpt-6.1-terra",
            "fiber/codex/gpt-6.1-sol",
            "fiber/codex/gpt-6.3-astra",
            "fiber/opencode-go/gpt-6-luna",
            "fiber/opencode-go/deepseek-v4.1-flash",
            "fiber/opencode-go/glm-5.3-flash",
            "claude-opus-5-6",
            "claude-sonnet-5-6",
            "claude-haiku-5-5",
        ] {
            assert!(price(model).is_some(), "missing price for {model}");
        }
        for (suffixed, base) in [
            ("fiber/codex/gpt-6-luna:xhigh", "fiber/codex/gpt-6-luna"),
            ("claude-opus-5-6:medium", "claude-opus-5-6"),
        ] {
            let expected = price(base).expect("base model must have a price");
            assert_eq!(price(suffixed), Some(expected), "{suffixed}");
        }
    }

    #[test]
    fn gpt_6_3_astra_is_priced_per_million() {
        // Short-context, short-retention rates from the model's OpenAI page.
        let m = "fiber/codex/gpt-6.3-astra";
        assert_eq!(cost(m, &million(|u| &mut u.input)), Some(8.0));
        assert_eq!(cost(m, &million(|u| &mut u.output)), Some(40.0));
        assert_eq!(cost(m, &million(|u| &mut u.cache_read)), Some(0.4));
        assert_eq!(cost(m, &million(|u| &mut u.cache_write)), Some(10.0));
    }

    #[test]
    fn provider_and_effort_are_respected() {
        assert_eq!(
            price("fiber/codex/gpt-6.1-terra:xhigh"),
            price("gpt-6.1-terra")
        );
        assert_eq!(price("claude-opus-5-6:medium"), price("claude-opus-5-6"));
        assert!(price("fiber/opencode-go/glm-5.3-flash").is_some());
        assert_eq!(
            cost(
                "fiber/opencode-go/glm-5.3-flash",
                &million(|u| &mut u.cache_write)
            ),
            None
        );
        assert_eq!(price("fiber/unknown/gpt-6.1-terra"), None);
    }

    #[test]
    fn a_model_with_no_price_has_no_cost() {
        assert_eq!(cost("claude-sonnet", &million(|u| &mut u.input)), None);
        assert_eq!(cost("model-a", &Usage::default()), None);
    }
}
