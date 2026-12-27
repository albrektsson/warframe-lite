//! What to write on the relic cards in view, and showing it over the game.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use wf_data::market::MarketClient;
use wf_ocr::gridscan::Card;
use wf_overlay::layer::{Cover, CoverSurface};
use wf_overlay::render::Font;
use wf_overlay::{RelicLabel, RelicMark};
use wf_relic::run_pick::{BestReason, SquadReason};
use wf_relic::{
    ItemIndex, PartQuantities, PicksInView, PriceCache, PriceOpts, PrimePart, Refinement, RelicContext,
    RelicIndex,
};

use crate::catalogues::LiveMastery;
use crate::screen::SharedScreen;

/// Relic prices move slowly and a page of cards is dozens of them, so a day-old
/// one isn't fetched again. Older ones are shown until the new one is in.
const PRICES: PriceOpts =
    PriceOpts { fresh_ttl: Duration::from_secs(24 * 3600), fetch_timeout: Duration::from_secs(8) };

/// A card's top-right corner from its name's centre, and the height of a name's
/// crop, on a 1440 pixels high game.
const CORNER: (f32, f32) = (106.0, -197.0);
const NAME_H: f32 = 84.0;

type RelicKey = (String, Refinement);
type RelicCard = Card<RelicKey>;

/// How long a judgement of the same cards stands. Prices still come in, and
/// counts still get confirmed, while the player looks at them.
const JUDGE_AGAIN: Duration = Duration::from_secs(1);

/// Judges which of the relics in the picker to run.
pub(crate) struct RelicJudge {
    mastery: LiveMastery,
    quantities: Arc<PartQuantities>,
    /// Market slugs by part.
    slugs: HashMap<PrimePart, String>,
    judged: Option<(Instant, Vec<RelicKey>, PicksInView)>,
}

impl RelicJudge {
    pub(crate) fn new(mastery: LiveMastery, quantities: Arc<PartQuantities>, items: &ItemIndex) -> Self {
        let slugs = items
            .all()
            .iter()
            .filter(|item| item.tags.iter().any(|tag| tag == "prime"))
            .map(|item| (wf_relic::prime_part(&item.name), item.slug.clone()))
            .collect();
        Self { mastery, quantities, slugs, judged: None }
    }

    fn judge(&mut self, in_view: Vec<RelicKey>, relics: &RelicIndex, prices: &PriceCache) -> &PicksInView {
        let stands = self.judged.as_ref().is_some_and(|(at, of, _)| at.elapsed() < JUDGE_AGAIN && *of == in_view);
        if !stands || self.mastery.has_changed().unwrap_or(false) {
            let mastery = self.mastery.borrow_and_update().clone();
            let inventory = wf_relic::OwnedInventory::open();
            let ctx = RelicContext {
                index: relics,
                mastery: &mastery,
                quantities: &self.quantities,
                owned_parts: &inventory.parts(),
            };
            let owned = inventory.relics().map(|s| s.value).unwrap_or_default();
            let pinned = wf_relic::pinned_primes(&wf_relic::wishlist::load());
            let rewards = self.reward_prices(&in_view, relics, prices);
            let picks = wf_relic::picks_in_view(&in_view, &owned, &rewards, &ctx, &pinned);
            self.judged = Some((Instant::now(), in_view, picks));
        }
        &self.judged.as_ref().expect("judged above").2
    }

    /// What each reward of `in_view` sells for, as far as that is known.
    fn reward_prices(
        &self,
        in_view: &[RelicKey],
        relics: &RelicIndex,
        prices: &PriceCache,
    ) -> HashMap<String, Option<u32>> {
        self.rewards(in_view, relics)
            .filter_map(|(name, slug)| Some((name.to_string(), prices.get(slug)?.value.lowest_sell)))
            .collect()
    }

    /// The name and market slug of every reward that can be sold.
    fn rewards<'a>(
        &'a self,
        in_view: &'a [RelicKey],
        relics: &'a RelicIndex,
    ) -> impl Iterator<Item = (&'a str, &'a String)> {
        relics
            .all()
            .iter()
            .filter(|relic| in_view.iter().any(|(code, _)| *code == relic.display))
            .flat_map(|relic| &relic.rewards)
            .filter_map(|r| Some((r.item_name.as_str(), self.slugs.get(&wf_relic::prime_part(&r.item_name))?)))
    }
}

/// Everything needed to label relic cards.
pub(crate) struct RelicLabels {
    pub(crate) relics: Arc<RelicIndex>,
    pub(crate) items: Arc<ItemIndex>,
    pub(crate) market: MarketClient,
    pub(crate) prices: Arc<PriceCache>,
    pub(crate) screen: SharedScreen,
    judge: RelicJudge,
    font: Option<Font>,
    surface: CoverSurface,
    /// What the surface shows: labels, the game window's corner, and opacity.
    shown: Option<(Vec<RelicLabel>, (i32, i32), f32)>,
    /// Prices asked for since the grid opened, so a failing one isn't retried
    /// on every frame.
    asked: HashSet<String>,
}

impl RelicLabels {
    pub(crate) fn new(
        relics: Arc<RelicIndex>,
        items: Arc<ItemIndex>,
        market: MarketClient,
        prices: Arc<PriceCache>,
        screen: SharedScreen,
        judge: RelicJudge,
    ) -> Self {
        let font = wf_overlay::load_font().inspect_err(|e| tracing::warn!("no relic labels: {e:#}")).ok();
        let surface = CoverSurface::start();
        Self { relics, items, market, prices, screen, judge, font, surface, shown: None, asked: HashSet::new() }
    }

    /// Label `cards`, on a game window whose top-left corner is at `window`. If
    /// the player is to `pick` one of them, mark which.
    pub(crate) fn show(&mut self, cards: &[&RelicCard], window: (i32, i32), pick: bool) {
        let Some(opacity) = self.screen.lock().opacity() else { return self.hide() };
        self.update_prices(cards, pick);
        let picks = if pick {
            let in_view = cards.iter().map(|card| card.key.clone()).collect();
            self.judge.judge(in_view, &self.relics, &self.prices).clone()
        } else {
            PicksInView::default()
        };
        let plat = |slug: &str| self.prices.get(slug)?.value.lowest_sell;
        let vaulted = |slug: &str| self.items.by_slug(slug).is_some_and(|item| item.vaulted);
        let scale = cards.first().map_or(1.0, |c| c.name.h as f32 / NAME_H);
        let mut labels: Vec<_> = cards.iter().filter_map(|card| label(card, &self.slug(card)?, &picks, vaulted, plat)).collect();
        labels.sort_by_key(|l| (l.top, l.right));

        let next = (!labels.is_empty()).then_some((labels, window, opacity));
        if next == self.shown {
            return;
        }
        self.surface.set(next.as_ref().zip(self.font.as_ref()).map(|((labels, window, opacity), font)| {
            let mut cover = cover(labels, *window, scale, font);
            cover.canvas.scale_alpha(*opacity);
            cover
        }));
        self.shown = next;
    }

    pub(crate) fn hide(&mut self) {
        if self.shown.take().is_some() {
            self.surface.set(None);
        }
    }

    /// The grid closed: nothing to label, and prices may be asked for again.
    pub(crate) fn close(&mut self) {
        self.hide();
        self.asked.clear();
    }

    fn slug(&self, card: &RelicCard) -> Option<String> {
        self.relics.best_match(&card.key.0).map(|relic| relic.slug())
    }

    /// Fetch missing and old prices in the background; a later [`Self::show`]
    /// picks them up.
    fn update_prices(&mut self, cards: &[&RelicCard], pick: bool) {
        let slugs: Vec<String> = cards
            .iter()
            .filter(|card| has_own_price(card))
            .filter_map(|card| self.slug(card))
            .filter(|slug| self.prices.get(slug).is_none_or(|price| price.age() >= PRICES.fresh_ttl))
            .collect();
        // Old prices of rewards will do to judge by; none at all won't.
        let in_view: Vec<RelicKey> = cards.iter().filter(|_| pick).map(|card| card.key.clone()).collect();
        let rewards = self.judge.rewards(&in_view, &self.relics).map(|(_, slug)| slug);
        let unknown = rewards.filter(|slug| self.prices.get(slug).is_none()).cloned();
        let slugs: Vec<String> = slugs.into_iter().chain(unknown).filter(|slug| self.asked.insert(slug.clone())).collect();
        if slugs.is_empty() {
            return;
        }
        let kind = if pick { wf_data::market_queue::Kind::Picker } else { wf_data::market_queue::Kind::Browser };
        let (market, prices) = (self.market.clone().with_kind(kind), self.prices.clone());
        tokio::spawn(async move {
            wf_relic::warm_prices(&slugs, &market, &prices, PRICES).await;
        });
    }
}

/// Whether the price on record is about this card. It's the lowest listing of
/// any refinement, which for a refined relic is most likely an Intact one's.
fn has_own_price(card: &RelicCard) -> bool {
    card.key.1 == Refinement::Intact
}

fn mark(key: &RelicKey, picks: &PicksInView) -> Option<RelicMark> {
    let spare = picks.spare_rad.as_ref().filter(|(card, _)| card == key);
    if let Some((_, reason)) = picks.best.as_ref().filter(|(card, _)| card == key) {
        let text = match reason {
            BestReason::Mastery { chance, pinned } => {
                let goal = if *pinned { "pinned" } else { "needed" };
                format!("{:.0}% {goal}", chance * 100.0)
            }
            BestReason::AveragePlat(plat) => format!("{plat:.1}p avg"),
        };
        return Some(if spare.is_some() { RelicMark::BestAndSpare(text) } else { RelicMark::Best(text) });
    }
    if let Some((_, plat)) = spare {
        return Some(RelicMark::SpareRad(format!("Spare {plat:.1}p")));
    }
    picks.save_for_squad.get(key).map(|reason| RelicMark::SaveForSquad(match reason {
        SquadReason::ValuableRare(plat) => format!("Rare {plat}p"),
        SquadReason::NeededRare => "Need rare".into(),
    }))
}

/// The label for `card`; `None` if there is nothing to say about it, or if its
/// corner is scrolled out of the list, where the label would cover the header.
fn label(
    card: &RelicCard,
    slug: &str,
    picks: &PicksInView,
    vaulted: impl Fn(&str) -> bool,
    plat: impl Fn(&str) -> Option<u32>,
) -> Option<RelicLabel> {
    let name = card.name;
    let scale = name.h as f32 / NAME_H;
    let from_centre = |start: u32, size: u32, offset: f32| {
        (start as f32 + size as f32 / 2.0 + offset * scale).round() as i32
    };
    let label = RelicLabel {
        right: from_centre(name.x, name.w, CORNER.0),
        top: from_centre(name.y, name.h, CORNER.1),
        mark: mark(&card.key, picks),
        vaulted: vaulted(slug),
        plat: has_own_price(card).then(|| plat(slug)).flatten(),
    };
    let list_top = wf_relic::RelicGridRegions::default_calibration().list_top as f32 * scale;
    ((label.mark.is_some() || label.vaulted || label.plat.is_some()) && label.top as f32 >= list_top).then_some(label)
}

/// Draw `labels`, given in window coordinates, on a canvas just covering them.
fn cover(labels: &[RelicLabel], window: (i32, i32), scale: f32, font: &Font) -> Cover {
    // Room for a label's text to the left of its corner, and every line below.
    let (w, h) = wf_overlay::render::relic_label_size(scale);
    let edges = |f: fn(&RelicLabel) -> i32| {
        let of = labels.iter().map(f);
        (of.clone().min().unwrap_or(0), of.max().unwrap_or(0))
    };
    let ((first, right), (top, last)) = (edges(|l| l.right), edges(|l| l.top));
    let (left, bottom) = (first - w, last + h);
    let moved: Vec<_> = labels
        .iter()
        .map(|l| RelicLabel { right: l.right - left, top: l.top - top, ..l.clone() })
        .collect();
    let size = ((right - left) as u32, (bottom - top) as u32);
    let canvas = wf_overlay::render_relic_labels(&moved, size, scale, font);
    Cover { canvas, x: window.0 + left, y: window.1 + top }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_ocr::gridscan::Rect;

    fn card(refinement: Refinement, name: Rect) -> RelicCard {
        Card { key: ("Neo N11".into(), refinement), name }
    }

    #[test]
    fn labels_sit_in_the_cards_corner_at_any_size() {
        let at = |name| label(&card(Refinement::Intact, name), "neo_n11_relic", &PicksInView::default(), |_| true, |_| Some(12)).unwrap();
        // Name centred on (1000, 700): the card's corner is up and to the right.
        let full = at(Rect { x: 875, y: 658, w: 250, h: 84 });
        assert_eq!(full, RelicLabel { right: 1106, top: 503, mark: None, vaulted: true, plat: Some(12) });
        let half = at(Rect { x: 437, y: 329, w: 126, h: 42 });
        assert_eq!((half.right, half.top), (553, 252));
    }

    #[test]
    fn a_refined_relic_gets_no_price_and_an_unremarkable_one_no_label() {
        let name = Rect { x: 875, y: 658, w: 250, h: 84 };
        let radiant = card(Refinement::Radiant, name);
        let none = PicksInView::default();
        let both = label(&radiant, "", &none, |_| true, |_| Some(12)).unwrap();
        assert_eq!((both.vaulted, both.plat), (true, None));
        assert_eq!(label(&radiant, "", &none, |_| false, |_| Some(12)), None);
        assert_eq!(label(&card(Refinement::Intact, name), "", &none, |_| false, |_| None), None);
    }

    #[test]
    fn a_relic_can_be_both_best_and_the_spare_rad() {
        let radiant = card(Refinement::Radiant, Rect { x: 875, y: 658, w: 250, h: 84 });
        let marks = |best: bool, spare: bool| {
            let picks = PicksInView {
                best: best.then(|| (radiant.key.clone(), BestReason::AveragePlat(4.25))),
                spare_rad: spare.then(|| (radiant.key.clone(), 4.25)),
                ..Default::default()
            };
            label(&radiant, "", &picks, |_| false, |_| None).and_then(|l| l.mark)
        };
        assert_eq!(marks(true, true), Some(RelicMark::BestAndSpare("4.2p avg".into())));
        assert_eq!(marks(false, true), Some(RelicMark::SpareRad("Spare 4.2p".into())));
        assert_eq!(marks(true, false), Some(RelicMark::Best("4.2p avg".into())));
    }

    #[test]
    fn badges_distinguish_pinned_parts_and_valuable_rares() {
        let key = ("Neo R1".into(), Refinement::Intact);
        for (pinned, text) in [(true, "11% pinned"), (false, "11% needed")] {
            let reason = BestReason::Mastery { chance: 0.11001, pinned };
            let picks = PicksInView { best: Some((key.clone(), reason)), ..Default::default() };
            assert_eq!(mark(&key, &picks), Some(RelicMark::Best(text.into())));
        }
        for (reason, text) in [(SquadReason::NeededRare, "Need rare"), (SquadReason::ValuableRare(95), "Rare 95p")] {
            let picks = PicksInView { save_for_squad: [(key.clone(), reason)].into(), ..Default::default() };
            assert_eq!(mark(&key, &picks), Some(RelicMark::SaveForSquad(text.into())));
        }
    }

    #[test]
    fn a_card_whose_corner_is_out_of_view_gets_no_label() {
        let at = |y| label(&card(Refinement::Intact, Rect { x: 875, y, w: 250, h: 84 }), "", &PicksInView::default(), |_| true, |_| None);
        assert!(at(427).is_some(), "top row, not scrolled");
        assert!(at(380).is_none());
    }

    #[test]
    fn a_cover_spans_its_labels_and_nothing_more() {
        let Ok(font) = wf_overlay::load_font() else { return };
        let at = |right, top| RelicLabel { right, top, mark: None, vaulted: true, plat: Some(12) };
        let cover = cover(&[at(300, 270), at(2000, 1080)], (1920, 40), 1.0, &font);
        assert_eq!((cover.x, cover.y), (1920 + 175, 40 + 270));
        assert_eq!((cover.canvas.width, cover.canvas.height), (1825, 922));
        assert!(cover.canvas.buf.iter().any(|b| *b != 0));
    }
}
