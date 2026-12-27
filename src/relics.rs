//! The relic, reward and mastery-plan commands, and the reward rows the overlay shares with them.

use anyhow::{Context, Result};
use wf_data::config::Config;
use wf_data::{http_client, market::MarketClient, worldstate};

use crate::catalogues::{load_mastery, load_quantities, load_vaulted, mastery_with};

/// Evaluate a set of relic reward names: fuzzy-match each to the item
/// catalogue, look up live plat + ducats, and mark the best picks. With no args,
/// uses a demo set (with deliberate OCR noise) to exercise fuzzy matching.
pub(crate) async fn relic_eval(config: &Config) -> Result<()> {
    let names: Vec<String> = {
        let args: Vec<String> = std::env::args().skip(2).collect();
        if args.is_empty() {
            vec![
                "M1RAGE PRIME BLUEPRINT".to_string(), // OCR noise: 1→I
                "Forma Blueprint".to_string(),
                "Braton Prime Receiver".to_string(),
                "Akbronco Prime Link".to_string(),
            ]
        } else {
            args
        }
    };

    println!("\n== Relic reward evaluation ==");
    let client = http_client();
    let index = wf_relic::ItemIndex::load_cached(&client, &config.market_platform).await?;
    println!("  catalogue: {} items", index.len());
    let market = MarketClient::new(client.clone(), config.market_platform.clone());
    let cache = wf_relic::price_cache(&config.market_platform);
    let vaulted = load_vaulted(&client, &index).await;

    let evals = wf_relic::evaluate_cached(
        &names,
        &index,
        &market,
        &cache,
        wf_relic::PriceOpts::default(),
        &vaulted,
    )
    .await;
    let mastery = load_mastery(config, &client).await;
    print_reward_table(&evals, &mastery);
    Ok(())
}

/// Owned-relic mastery guide: for each relic, which rewards you haven't mastered,
/// plus the relic's market price. `wf-lite relics <code…>` treats the given relic
/// codes (e.g. `axi h3 meso n11`) as owned and prices them; with no args it lists
/// every relic that contains an unmastered reward (no prices).
pub(crate) async fn relics_cmd(config: &Config) -> Result<()> {
    let client = http_client();
    let index = wf_relic::RelicIndex::load_cached(&client).await?;
    let mastery = load_mastery(config, &client).await;
    println!(
        "\n== Relic guide ({} relics; {}) ==",
        index.len(),
        mastery.summary()
    );

    // Args are relic codes (owned). Adjacent tokens like "axi h3" join into one.
    let args: Vec<String> = std::env::args().skip(2).collect();
    let owned: Vec<&wf_relic::RelicInfo> = if args.is_empty() {
        index.all().iter().collect()
    } else {
        pair_relic_codes(&args)
            .iter()
            .filter_map(|c| index.best_match(c))
            .collect()
    };

    let mut picks: Vec<wf_relic::RelicPick> = Vec::new();
    let price = !args.is_empty(); // only price an explicit owned set (avoids 700+ calls)
    let market = MarketClient::new(client.clone(), config.market_platform.clone());
    let cache = wf_relic::price_cache(&config.market_platform);
    for r in owned {
        let unmastered = r.unmastered(&mastery);
        if unmastered.is_empty() {
            continue;
        }
        let plat = if price {
            wf_relic::cached_plat(&cache, &market, &r.slug(), wf_relic::PriceOpts::default()).await
        } else {
            None
        };
        picks.push(wf_relic::RelicPick {
            display: r.display.clone(),
            count: 1,
            unmastered,
            plat,
        });
    }
    cache.save();
    wf_relic::rank_relics(&mut picks);

    if picks.is_empty() {
        println!("  no relics with unmastered rewards found");
        return Ok(());
    }
    for p in picks.iter().take(if price { picks.len() } else { 40 }) {
        let plat = p.plat.map(|v| format!("{v}p")).unwrap_or_else(|| "—".into());
        println!(
            "  {:<10} {:>5}  {} unmastered: {}",
            p.display,
            plat,
            p.unmastered.len(),
            p.unmastered.join(", ")
        );
    }
    if !price {
        println!("\n  (pass relic codes to price them, e.g. `wf-lite relics meso n11 axi h3`)");
    }
    Ok(())
}

/// Map ranked relic picks to overlay rows (top preview reward + counts).
fn relic_rows(picks: &[wf_relic::RelicPick]) -> Vec<wf_overlay::RelicRow> {
    picks
        .iter()
        .map(|p| wf_overlay::RelicRow {
            name: p.display.clone(),
            count: p.count,
            unmastered: p.unmastered.len() as u32,
            top_reward: p.unmastered.first().cloned().unwrap_or_default(),
            plat: p.plat,
        })
        .collect()
}

/// Render the relic-guide overlay panel from a demo owned set, to a PNG.
pub(crate) async fn relic_guide_png(config: &Config) -> Result<()> {
    println!("\n== Rendering relic guide panel ==");
    let client = http_client();
    let index = wf_relic::RelicIndex::load_cached(&client).await?;
    let mastery = load_mastery(config, &client).await;
    let market = MarketClient::new(client.clone(), config.market_platform.clone());
    let cache = wf_relic::price_cache(&config.market_platform);

    let mut picks = Vec::new();
    for code in ["axi a1", "neo v9", "meso n11", "lith g4", "axi h3"] {
        if let Some(r) = index.best_match(code) {
            let unmastered = r.unmastered(&mastery);
            if unmastered.is_empty() {
                continue;
            }
            let plat =
                wf_relic::cached_plat(&cache, &market, &r.slug(), wf_relic::PriceOpts::default())
                    .await;
            picks.push(wf_relic::RelicPick {
                display: r.display.clone(),
                count: 1,
                unmastered,
                plat,
            });
        }
    }
    cache.save();
    wf_relic::rank_relics(&mut picks);

    let font = wf_overlay::load_font()?;
    let canvas = wf_overlay::render_relic_panel(&relic_rows(&picks), &font);
    let img = image::RgbaImage::from_raw(canvas.width, canvas.height, canvas.buf)
        .context("canvas -> image")?;
    let out = "relic-guide.png";
    img.save(out).map_err(|e| anyhow::anyhow!("saving {out}: {e}"))?;
    println!("  {}x{} panel saved to {out}", img.width(), img.height());
    Ok(())
}

/// Join relic-code tokens into `"tier code"` pairs, so `["axi","h3","meso","n11"]`
/// becomes `["axi h3", "meso n11"]`. A token that is itself a known era starts a
/// new pair.
fn pair_relic_codes(tokens: &[String]) -> Vec<String> {
    const ERAS: &[&str] = &["lith", "meso", "neo", "axi", "requiem"];
    let mut out = Vec::new();
    let mut cur = String::new();
    for t in tokens {
        if ERAS.contains(&t.to_lowercase().as_str()) {
            if !cur.is_empty() {
                out.push(cur.clone());
            }
            cur = t.clone();
        } else {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(t);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Fissure-planning helper: for each prime you haven't mastered, which of your
/// owned relics (from the last scan, persisted across sessions) can still drop
/// it, and how many — so you know which fissure tier to prioritise running.
/// `wf-lite mastery-plan`.
pub(crate) async fn mastery_plan_cmd(config: &Config) -> Result<()> {
    let inventory = wf_relic::OwnedInventory::open();
    let Some(owned) = inventory.relics() else {
        anyhow::bail!(
            "no owned-relic data yet. Run `wf-lite overlay` (or the tray) and open the in-game \
             Void Relics screen once — it scans automatically as you scroll."
        );
    };

    // Per-entry scan ages are the authoritative freshness signal now; summarise
    // them as a range for the header (the file-level stamp is just when it was
    // last written).
    let age_note = match wf_relic::intact_age_range(&owned.value) {
        Some((newest, oldest)) if newest == oldest => wf_data::cache::format_age(oldest),
        Some((newest, oldest)) => {
            format!("{} – {}", wf_data::cache::format_age(newest), wf_data::cache::format_age(oldest))
        }
        None => wf_data::cache::format_age(owned.age()),
    };
    println!("\n== Mastery plan (owned relics scanned {age_note}) ==");
    let client = http_client();
    let index = wf_relic::RelicIndex::load_cached(&client).await?;
    let quantities = load_quantities(&client).await;
    let mastery = mastery_with(config, &client, &quantities).await;
    let evidence = wf_relic::owned_evidence(&owned.value);
    let owned_parts = inventory.parts();

    // Price every owned relic (not the whole catalogue) so the breakdown can
    // list cheapest first — the mastery_plan_cmd equivalent of relics_cmd's
    // per-relic pricing.
    let market = MarketClient::new(client.clone(), config.market_platform.clone());
    let cache = wf_relic::price_cache(&config.market_platform);
    let mut relic_prices: std::collections::HashMap<String, Option<u32>> = std::collections::HashMap::new();
    for relic in index.all() {
        if !evidence.contains_key(&relic.display) {
            continue;
        }
        let plat =
            wf_relic::cached_plat(&cache, &market, &relic.slug(), wf_relic::PriceOpts::default()).await;
        relic_prices.insert(relic.slug(), plat);
    }
    cache.save();

    let ctx = wf_relic::RelicContext {
        index: &index,
        mastery: &mastery,
        quantities: &quantities,
        owned_parts: &owned_parts,
    };
    let plans = wf_relic::mastery_plan(&evidence, &relic_prices, &std::collections::HashMap::new(), &ctx);

    if plans.is_empty() {
        println!("  no unmastered primes found among your scanned relics");
        return Ok(());
    }

    // Cross-reference against currently active fissures so the breakdown can
    // flag which relics are actionable right now.
    let active_tiers: std::collections::HashSet<String> = worldstate::fetch(&client)
        .await
        .map(|ws| ws.active_fissure_tiers())
        .unwrap_or_default();

    println!("  {:<24} {:>6}", "unmastered prime", "owned");
    for p in &plans {
        println!("  {:<24} {:>6}", truncate_str(&p.prime, 24), p.total_owned);
        for g in &p.parts {
            let need = g.build_quantity.map(|q| format!(" (need x{q})")).unwrap_or_default();
            let breakdown = g
                .relics
                .iter()
                .map(|r| {
                    let live =
                        if active_tiers.contains(wf_relic::tier_of(&r.relic_display)) { "*" } else { "" };
                    let price = r.plat.map(|p| format!(" ({p}p)")).unwrap_or_default();
                    let qty = match r.evidence {
                        wf_relic::RelicEvidence::Confirmed(n) => format!("x{n}"),
                        wf_relic::RelicEvidence::SeenOnly => "seen".to_string(),
                    };
                    format!("{}{live} {qty}{price}", r.relic_display)
                })
                .collect::<Vec<_>>()
                .join(", ");
            println!("      {:<16}{need}  {breakdown}", g.part.part);
        }
    }
    println!("\n  * = a fissure of that relic's tier is active right now");
    Ok(())
}

/// Map evaluated rewards to overlay rows (matched name, plat, best pick,
/// mastery, owned Prime Part count, wishlist status).
///
/// `owned_parts` supplies each unmastered row's `owned_count` — the
/// Inventory/Sell screen's scanned owned-Prime-Part counts (see issue #37's
/// downstream-wiring decision). A mastered row never carries a count: the
/// player already has the item, so "how many parts" stops being interesting.
/// `wishlist` supplies `wishlisted` via the same matched-name → `PrimePart`
/// key `wf-browse`'s Primes tab pins (see ADR-0004).
pub(crate) fn reward_rows(
    evals: &[wf_relic::RewardEval],
    mastery: &wf_relic::MasterySet,
    owned_parts: &wf_relic::OwnedParts,
    wishlist: &wf_relic::Wishlist,
) -> Vec<wf_overlay::RewardRow> {
    let bp = wf_relic::best_pick(evals, mastery);
    evals
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mastered = e
                .matched_name
                .as_deref()
                .is_some_and(|n| mastery.is_mastered(n));
            let owned_count = e.matched_name.as_deref().filter(|_| !mastered).and_then(|n| {
                owned_parts.count(&wf_relic::prime_part(n))
            });
            let wishlisted = e.matched_name.as_deref().is_some_and(|n| {
                wishlist.contains(&wf_relic::wishlist::key(&wf_relic::prime_part(n)))
            });
            wf_overlay::RewardRow {
                name: e.matched_name.clone().unwrap_or_else(|| e.ocr.clone()),
                plat: e.plat,
                best_pick: Some(i) == bp,
                mastered,
                owned_count,
                vaulted: e.vaulted,
                wishlisted,
            }
        })
        .collect()
}

/// Print a ranked reward table: plat, best-pick marker, and mastery status.
pub(crate) fn print_reward_table(evals: &[wf_relic::RewardEval], mastery: &wf_relic::MasterySet) {
    let best_pick = wf_relic::best_pick(evals, mastery);
    println!("  {:<26} {:>6}  {:<9} match", "reward", "plat", "mastery");
    for (i, e) in evals.iter().enumerate() {
        let mark = if Some(i) == best_pick { " ⭐pick" } else { "" };
        let name = e.matched_name.as_deref().unwrap_or("(no match)");
        let mastered = match e.matched_name.as_deref().map(|n| mastery.status(n)) {
            Some(Some(true)) => "MASTERED",
            Some(None) => "unknown",
            Some(Some(false)) | None => "—",
        };
        println!(
            "  {:<26} {:>6}  {:<9} {} ({:.0}%){}",
            truncate_str(name, 26),
            e.plat.map(|p| p.to_string()).unwrap_or_else(|| "—".into()),
            mastered,
            truncate_str(&e.ocr, 22),
            e.score * 100.0,
            mark
        );
    }
}

fn truncate_str(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n.saturating_sub(1)).chain(['…']).collect()
    }
}
