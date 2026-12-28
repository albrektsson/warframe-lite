//! What the rest of warframe-lite shares: its external data sources, the disk
//! [`cache`], and the [`config`] file.
//!
//! * [`worldstate`] — live Void Fissures from DE's own world state.
//! * [`market`] — trade prices from [warframe.market](https://warframe.market).
//!
//! Both sources are read-only public HTTP APIs, so nothing here requires an
//! account or touches the game process.

pub mod cache;
pub mod config;
pub mod items;
pub mod market;
pub mod market_queue;
mod nodes;
pub mod poll;
pub mod polarity;
mod rate_limit;
pub mod riven_market;
pub mod session;
pub mod worldstate;

pub use polarity::Polarity;

use std::time::Duration;

/// Build a shared [`reqwest::Client`] with a descriptive user agent and sane
/// timeouts. warframe.market in particular expects a real, identifying user
/// agent (`Name/version (+contact-url)`, per its anti-impersonation rules —
/// see `docs.warframe.market/docs/rules/overview`), not just a bare name.
pub fn http_client() -> reqwest::Client {
    client_builder().build().expect("failed to build HTTP client")
}

fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(concat!(
            "warframe-lite/",
            env!("CARGO_PKG_VERSION"),
            " (+",
            env!("CARGO_PKG_REPOSITORY"),
            ")"
        ))
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(15))
}

/// User-Agent to send on calls to Digital Extremes' own `api.warframe.com`
/// endpoints (`wf_relic::mastery`'s profile fetch, `wf-mem`'s `inventory.php`
/// token-relay) — deliberately *not* [`http_client`]'s honest, self-
/// identifying default. Two community tools that have hit these same
/// endpoints for years without issue — WFHelper's `apiHelperRunner.ts`, and
/// the `calamity-inc/Soup` HTTP library behind the original
/// `Sainan/warframe-api-helper` PoC — both independently send a spoofed
/// browser-style UA specifically here (and only here: WFHelper still uses
/// its own honest `"WFHelper"` UA against GitHub). This matches that prior
/// art instead of being the one non-browser-looking UA on DE's own domain.
/// `warframe.market` is unaffected — its documented contract wants the
/// opposite (an honest, contactable UA) and still gets [`http_client`]'s
/// default.
///
/// Set this via `.header("User-Agent", DE_USER_AGENT)` on the individual
/// request, not on the shared client: reqwest only fills in a client-level
/// default header when the request doesn't already set that header itself
/// (see `reqwest::Client::execute_request`), so a per-request override like
/// this replaces the default cleanly rather than sending both.
pub const DE_USER_AGENT: &str = "Mozilla/5.0";

// A child can inherit open file locks until exec. Keep process creation
// separate from tests that assert immediate lock release on drop.
#[cfg(test)]
static PROCESS_LOCK_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_matches_the_documented_contact_format() {
        // reqwest only merges the client's default headers (incl. `user_agent`)
        // in at send time, not into a `.build()`'d `Request` — so this checks
        // the client's `Debug` output, which does include them, instead of
        // requiring a live send.
        let debug = format!("{:?}", http_client());
        let expected_ua = concat!(
            "warframe-lite/",
            env!("CARGO_PKG_VERSION"),
            " (+",
            env!("CARGO_PKG_REPOSITORY"),
            ")"
        );
        assert!(
            debug.contains(expected_ua),
            "expected User-Agent {expected_ua:?} in client debug output: {debug}"
        );
    }
}
