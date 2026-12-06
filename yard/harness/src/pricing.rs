//! Cost for a run whose harness reported none, from its token counts and a
//! price per model.
//!
//! `cost` is copied from aakshintala/delegate `src/pricing.rs`
//! (`compute_cost`), and the prices are the Claude rows of its
//! `config/models.json`, at commit d49f502d038d0eb01c0abac6388e2f7387591f8e.

use crate::Usage;

/// US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

const PRICES: [(&str, Price); 3] = [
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
];

/// The price of a model by its exact name. None for a model with no price.
pub fn price(model: &str) -> Option<Price> {
    PRICES.iter().find(|(m, _)| *m == model).map(|(_, p)| *p)
}

/// The estimated cost of `usage` on `model`; None when the model has no price.
pub fn cost(model: &str, usage: &Usage) -> Option<f64> {
    let p = price(model)?;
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
    fn each_count_is_priced_per_million() {
        let m = "claude-sonnet-5-5";
        assert_eq!(cost(m, &million(|u| &mut u.input)), Some(2.0));
        assert_eq!(cost(m, &million(|u| &mut u.output)), Some(10.0));
        assert_eq!(cost(m, &million(|u| &mut u.cache_read)), Some(0.2));
        assert_eq!(cost(m, &million(|u| &mut u.cache_write)), Some(2.5));
    }

    #[test]
    fn a_model_with_no_price_has_no_cost() {
        assert_eq!(cost("claude-sonnet", &million(|u| &mut u.input)), None);
        assert_eq!(cost("model-a", &Usage::default()), None);
    }
}
