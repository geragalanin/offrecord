//! List prices used to estimate what each request cost. Providers bill from
//! their own records; these numbers only power Offrecord's estimates.

use jiff::civil::Date;

use crate::time::{TimeZone, Timestamp};

/// When the prices below were last checked.
pub const PRICES_AS_OF: &str = "2026-12";

/// USD per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LlmPrice {
    pub input: f64,
    pub output: f64,
    /// Cached input reads; `None` = billed like regular input.
    pub cache_read: Option<f64>,
    /// Cache writes; `None` = billed like regular input.
    pub cache_write: Option<f64>,
}

const fn price(input: f64, output: f64) -> LlmPrice {
    LlmPrice {
        input,
        output,
        cache_read: None,
        cache_write: None,
    }
}

const fn cached(input: f64, output: f64, read: f64, write: f64) -> LlmPrice {
    LlmPrice {
        input,
        output,
        cache_read: Some(read),
        cache_write: Some(write),
    }
}

const fn cached_reads(input: f64, output: f64, read: f64) -> LlmPrice {
    LlmPrice {
        input,
        output,
        cache_read: Some(read),
        cache_write: None,
    }
}

/// Price for a notes model now, if known. Local servers are free.
pub fn llm_price(provider: &str, model: &str) -> Option<LlmPrice> {
    llm_price_on(
        provider,
        model,
        Timestamp::now().to_zoned_datetime(TimeZone::UTC).date(),
    )
}

fn llm_price_on(provider: &str, model: &str, day: Date) -> Option<LlmPrice> {
    if matches!(provider, "ollama" | "lmstudio") {
        return Some(price(0.0, 0.0));
    }
    let m = model.to_ascii_lowercase();
    let p = match (provider, m.as_str()) {
        // Anthropic: 5-minute cache writes cost 1.25x input.
        ("anthropic", "claude-opus-5-5") => cached(4.0, 20.0, 0.20, 5.0),
        ("anthropic", "claude-opus-5") => cached(5.0, 25.0, 0.50, 6.25),
        ("anthropic", "claude-sonnet-5-5") => cached(2.0, 10.0, 0.10, 2.5),
        ("anthropic", "claude-sonnet-5") => cached(2.0, 10.0, 0.20, 2.5),
        ("anthropic", "claude-haiku-5-5") => cached(0.10, 0.50, 0.01, 0.125),
        ("anthropic", "claude-fable-5-2") => cached(8.0, 40.0, 0.20, 10.0),
        ("anthropic", "claude-opus-4-8") => cached(5.0, 25.0, 0.50, 6.25),
        // OpenAI caches on its own; writes cost 1.25x input here too.
        ("openai", "gpt-6.2-astra") => cached(8.0, 40.0, 0.40, 10.0),
        ("openai", "gpt-6.2-sol") => cached(2.0, 10.0, 0.10, 2.5),
        ("openai", "gpt-6.1-terra") => cached(1.0, 5.0, 0.05, 1.25),
        ("openai", "gpt-6-luna") => cached(0.10, 0.50, 0.01, 0.125),
        ("xai", "grok-4.7") => price(2.0, 6.0),
        // Half price until the end of 2026.
        ("gemini", "gemini-3.8-flash" | "gemini-3.6-flash") if day.year() < 2027 => {
            cached_reads(0.75, 3.75, 0.075)
        }
        ("gemini", "gemini-3.8-flash" | "gemini-3.6-flash") => cached_reads(1.50, 7.50, 0.15),
        ("gemini", "gemini-3.5-flash-lite") => cached_reads(0.30, 2.50, 0.03),
        _ => return None,
    };
    Some(p)
}

/// Speech-to-text price per hour of audio, if known.
pub fn stt_price_per_hour(provider: &str, model: &str) -> Option<f64> {
    match (provider, model) {
        ("xai", _) => Some(0.10),
        // $0.0045 a minute.
        ("openai", "gpt-transcribe") => Some(0.27),
        // OpenRouter's catalog lists these per second of audio.
        ("openrouter", "elevenlabs/scribe-v2") => Some(0.22),
        ("openrouter", "deepgram/nova-3") => Some(0.258),
        ("openrouter", "nvidia/nemotron-3.5-transcribe") => Some(0.06),
        _ => None,
    }
}

/// Token counts reported by a language-model response.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TokenUsage {
    /// Uncached input tokens.
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Cost the provider reported itself (OpenRouter, xAI).
    pub reported_cost_usd: Option<f64>,
}

impl TokenUsage {
    /// Two requests' usage together.
    pub fn plus(&self, other: &TokenUsage) -> TokenUsage {
        TokenUsage {
            input: self.input + other.input,
            output: self.output + other.output,
            cache_read: self.cache_read + other.cache_read,
            cache_write: self.cache_write + other.cache_write,
            // Only when both say it: part of the cost would pass for all of it.
            reported_cost_usd: match (self.reported_cost_usd, other.reported_cost_usd) {
                (Some(a), Some(b)) => Some(a + b),
                (a, None) if *other == TokenUsage::default() => a,
                (None, b) if *self == TokenUsage::default() => b,
                _ => None,
            },
        }
    }
}

/// What the provider says a request cost, from the `usage` of its answer:
/// OpenRouter in dollars, xAI in ticks, 10^10 to the dollar. When OpenRouter
/// used the user's own key of a provider, `cost` is only its fee, and the
/// provider's bill is in the details.
pub fn reported_cost(usage: &serde_json::Value) -> Option<f64> {
    let number = |ptr: &str| usage.pointer(ptr).and_then(|x| x.as_f64());
    if let Some(ticks) = number("/cost_in_usd_ticks") {
        return Some(ticks / 1e10);
    }
    let charged = number("/cost")?;
    if usage.get("is_byok").and_then(|b| b.as_bool()) != Some(true) {
        return Some(charged);
    }
    Some(charged + number("/cost_details/upstream_inference_cost")?)
}

/// Estimated cost of one request, or `None` when the model's price is unknown.
pub fn llm_cost(provider: &str, model: &str, usage: &TokenUsage) -> Option<f64> {
    if let Some(c) = usage.reported_cost_usd {
        return Some(c);
    }
    let p = llm_price(provider, model)?;
    let per = |tokens: u64, rate: f64| tokens as f64 * rate / 1_000_000.0;
    Some(
        per(usage.input, p.input)
            + per(usage.output, p.output)
            + per(usage.cache_read, p.cache_read.unwrap_or(p.input))
            + per(usage.cache_write, p.cache_write.unwrap_or(p.input)),
    )
}

pub fn stt_cost(provider: &str, model: &str, audio_ms: u64) -> Option<f64> {
    stt_price_per_hour(provider, model).map(|h| h * audio_ms as f64 / 3_600_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llm_costs() {
        let u = TokenUsage {
            input: 1_000_000,
            output: 100_000,
            cache_read: 1_000_000,
            cache_write: 0,
            reported_cost_usd: None,
        };
        let c = llm_cost("anthropic", "claude-opus-5-5", &u).unwrap();
        assert!((c - (4.0 + 2.0 + 0.2)).abs() < 1e-9, "{c}");
        assert_eq!(llm_cost("ollama", "llama3.3", &u), Some(0.0));
        assert_eq!(llm_cost("gemini", "unknown-model", &u), None);
        let on = |y, m, d| {
            let day = jiff::civil::date(y, m, d);
            llm_price_on("gemini", "gemini-3.8-flash", day)
                .unwrap()
                .output
        };
        assert_eq!((on(2026, 12, 31), on(2027, 1, 1)), (3.75, 7.50));
        let reported = TokenUsage {
            reported_cost_usd: Some(0.0123),
            ..u
        };
        assert_eq!(llm_cost("openrouter", "anything", &reported), Some(0.0123));
    }

    #[test]
    fn every_model_to_choose_for_notes_has_a_price() {
        for p in crate::providers::PROVIDERS {
            // OpenRouter reports what each request cost.
            for model in p.llm_models.iter().filter(|_| p.id != "openrouter") {
                assert!(llm_price(p.id, model).is_some(), "{} {model}", p.id);
            }
        }
    }

    #[test]
    fn stt_costs() {
        let c = stt_cost("xai", "grok-voice-transcribe-2.0", 1_800_000).unwrap();
        assert!((c - 0.05).abs() < 1e-9);
        assert!(stt_cost("other", "x", 1).is_none());
        let c = stt_cost("openrouter", "elevenlabs/scribe-v2", 3_600_000).unwrap();
        assert!((c - 0.22).abs() < 1e-9);
    }

    #[test]
    fn usage_adds_up() {
        let a = TokenUsage {
            input: 10,
            output: 2,
            cache_read: 0,
            cache_write: 100,
            reported_cost_usd: None,
        };
        let b = TokenUsage {
            reported_cost_usd: Some(0.5),
            ..a
        };
        let sum = b.plus(&b);
        assert_eq!((sum.input, sum.output, sum.cache_write), (20, 4, 200));
        assert_eq!(sum.reported_cost_usd, Some(1.0));
        assert_eq!(a.plus(&a).reported_cost_usd, None);
        // The first request of a sum.
        let none = TokenUsage::default();
        assert_eq!(none.plus(&b), b);
        assert_eq!(b.plus(&none), b);
        // One answer without a cost: estimate both instead.
        assert_eq!(a.plus(&b).reported_cost_usd, None);
        assert_eq!(b.plus(&a).reported_cost_usd, None);
    }

    #[test]
    fn openai_caching_has_its_own_prices() {
        let u = TokenUsage {
            input: 1_000,
            output: 0,
            cache_read: 20_000,
            cache_write: 10_000,
            reported_cost_usd: None,
        };
        let c = llm_cost("openai", "gpt-6.2-sol", &u).unwrap();
        assert!((c - (0.002 + 0.002 + 0.025)).abs() < 1e-12, "{c}");
    }

    #[test]
    fn takes_the_cost_the_provider_reports() {
        use serde_json::json;
        assert_eq!(reported_cost(&json!({"cost": 0.0123})), Some(0.0123));
        let xai = reported_cost(&json!({"cost_in_usd_ticks": 37_756_000u64})).unwrap();
        assert!((xai - 0.0037756).abs() < 1e-12, "{xai}");
        assert_eq!(reported_cost(&json!({"prompt_tokens": 10})), None);

        // OpenRouter's own key: the details repeat what it charged.
        let own = json!({"cost": 0.02, "is_byok": false,
            "cost_details": {"upstream_inference_cost": 0.02}});
        assert_eq!(reported_cost(&own), Some(0.02));
        // The user's key: a fee, and the provider's bill.
        let byok = json!({"cost": 0.001, "is_byok": true,
            "cost_details": {"upstream_inference_cost": 0.02}});
        assert!((reported_cost(&byok).unwrap() - 0.021).abs() < 1e-12);
        let unsaid = json!({"cost": 0.001, "is_byok": true,
            "cost_details": {"upstream_inference_cost": null}});
        assert_eq!(reported_cost(&unsaid), None);
    }
}
