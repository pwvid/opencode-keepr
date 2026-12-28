//! Refusal classification for the guard.
//!
//! Not every "limit" is the same. A network-scoped free-tier refusal is
//! moved past by a fresh address, so it should rotate immediately instead
//! of waiting out the provider's retry window. A provider-requested delay
//! is the provider's own backoff and should be capped, not multiplied by
//! rotations. And a refusal on OpenCode's own anonymous free tier
//! (`opencode/...`) is a rate window no address can move: spinning
//! through the whole pool just burns addresses for nothing.
//! Ported from opencode-hop's refusal handling.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalKind {
    /// The address itself is out of today's free messages. Rotate now.
    Network,
    /// A provider asked us to wait. Cap the wait, don't rotate through it.
    Provider,
    /// OpenCode's anonymous free tier: no address helps until the daily reset.
    FreeTier,
    /// Nothing recognizable: keep today's behavior.
    Unknown,
}

const FREE_TIER_PREFIXES: &[&str] = &["opencode/"];

/// Classify a refusal from the model id (`provider/model`) and the error
/// text (log line or assistant-message error JSON, lowercased here).
pub fn classify(model: &str, error_text: &str) -> RefusalKind {
    let model = model.to_ascii_lowercase();
    if FREE_TIER_PREFIXES.iter().any(|p| model.starts_with(p)) {
        return RefusalKind::FreeTier;
    }
    let text = error_text.to_ascii_lowercase();
    if text.contains("free-limit")
        || text.contains("free limit")
        || text.contains("provider.free-limit")
        || text.contains("used today's free")
        || text.contains("used todays free")
    {
        return RefusalKind::Network;
    }
    if text.contains("retry-after")
        || text.contains("retryafter")
        || text.contains("retry after")
        || text.contains("try again in")
        || text.contains("too many requests")
    {
        return RefusalKind::Provider;
    }
    RefusalKind::Unknown
}

/// Cap a provider-requested wait at two minutes (seconds).
#[allow(dead_code)]
pub fn cap_provider_wait(seconds: f64) -> f64 {
    if seconds.is_finite() && seconds > 0.0 {
        seconds.min(120.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_tier_models_are_never_rotated() {
        assert_eq!(
            classify("opencode/gpt-5-free", "provider.free-limit"),
            RefusalKind::FreeTier
        );
        assert_eq!(
            classify("OpenCode/deepseek-free", "anything"),
            RefusalKind::FreeTier
        );
    }

    #[test]
    fn network_refusals_rotate_immediately() {
        assert_eq!(
            classify("anthropic/claude-x", "You've used today's free messages"),
            RefusalKind::Network
        );
        assert_eq!(
            classify("openai/gpt-x", "provider.free-limit retryAfterMs=3600000"),
            RefusalKind::Network
        );
    }

    #[test]
    fn provider_waits_are_capped() {
        assert_eq!(
            classify(
                "anthropic/claude-x",
                "429 too many requests, retry after 900s"
            ),
            RefusalKind::Provider
        );
        assert_eq!(cap_provider_wait(900.0), 120.0);
        assert_eq!(cap_provider_wait(30.0), 30.0);
        assert_eq!(cap_provider_wait(0.0), 0.0);
        assert_eq!(cap_provider_wait(f64::NAN), 0.0);
    }

    #[test]
    fn unrecognized_errors_keep_current_behavior() {
        assert_eq!(
            classify("anthropic/claude-x", "connection reset by peer"),
            RefusalKind::Unknown
        );
    }
}
