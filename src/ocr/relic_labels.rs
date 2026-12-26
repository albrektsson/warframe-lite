//! What to write on the relic cards in view, and showing it over the game.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use wf_data::market::MarketClient;
use wf_ocr::gridscan::Card;
use wf_overlay::layer::{Cover, CoverSurface};
use wf_overlay::render::Font;
use wf_overlay::RelicLabel;
use wf_relic::{ItemIndex, PriceCache, PriceOpts, Refinement, RelicIndex};

use crate::screen::SharedScreen;

/// Relic prices move slowly and a page of cards is dozens of them, so a day-old
/// one isn't fetched again. Older ones are shown until the new one is in.
const PRICES: PriceOpts =
    PriceOpts { fresh_ttl: Duration::from_secs(24 * 3600), fetch_timeout: Duration::from_secs(8) };

/// A card's top-right corner from its name's centre, and the height of a name's
/// crop, on a 1440 pixels high game.
const CORNER: (f32, f32) = (106.0, -197.0);
const NAME_H: f32 = 84.0;

type RelicCard = Card<(String, Refinement)>;

/// Everything needed to label relic cards.
pub(crate) struct RelicLabels {
    pub(crate) relics: Arc<RelicIndex>,
    pub(crate) items: Arc<ItemIndex>,
    pub(crate) market: MarketClient,
    pub(crate) prices: Arc<PriceCache>,
    pub(crate) screen: SharedScreen,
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
    ) -> Self {
        let font = wf_overlay::load_font().inspect_err(|e| tracing::warn!("no relic labels: {e:#}")).ok();
        let surface = CoverSurface::start();
        Self { relics, items, market, prices, screen, font, surface, shown: None, asked: HashSet::new() }
    }

    /// Label `cards`, on a game window whose top-left corner is at `window`.
    pub(crate) fn show(&mut self, cards: &[&RelicCard], window: (i32, i32)) {
        let Some(opacity) = self.screen.lock().opacity() else { return self.hide() };
        self.update_prices(cards);
        let plat = |slug: &str| self.prices.get(slug)?.value.lowest_sell;
        let vaulted = |slug: &str| self.items.by_slug(slug).is_some_and(|item| item.vaulted);
        let scale = cards.first().map_or(1.0, |c| c.name.h as f32 / NAME_H);
        let mut labels: Vec<_> = cards.iter().filter_map(|card| label(card, &self.slug(card)?, vaulted, plat)).collect();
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
    fn update_prices(&mut self, cards: &[&RelicCard]) {
        let slugs: Vec<String> = cards
            .iter()
            .filter(|card| has_own_price(card))
            .filter_map(|card| self.slug(card))
            .filter(|slug| self.prices.get(slug).is_none_or(|price| price.age() >= PRICES.fresh_ttl))
            .collect();
        let slugs: Vec<String> = slugs.into_iter().filter(|slug| self.asked.insert(slug.clone())).collect();
        if slugs.is_empty() {
            return;
        }
        let (market, prices) = (self.market.clone(), self.prices.clone());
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

/// The label for `card`; `None` if there is nothing to say about it, or if its
/// corner is scrolled out of the list, where the label would cover the header.
fn label(
    card: &RelicCard,
    slug: &str,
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
        vaulted: vaulted(slug),
        plat: has_own_price(card).then(|| plat(slug)).flatten(),
    };
    let list_top = wf_relic::RelicGridRegions::default_calibration().list_top as f32 * scale;
    ((label.vaulted || label.plat.is_some()) && label.top as f32 >= list_top).then_some(label)
}

/// Draw `labels`, given in window coordinates, on a canvas just covering them.
fn cover(labels: &[RelicLabel], window: (i32, i32), scale: f32, font: &Font) -> Cover {
    // Room for a label's text to the left of its corner, and both lines below.
    let (w, h) = ((150.0 * scale) as i32, (60.0 * scale) as i32);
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
        let at = |name| label(&card(Refinement::Intact, name), "neo_n11_relic", |_| true, |_| Some(12)).unwrap();
        // Name centred on (1000, 700): the card's corner is up and to the right.
        let full = at(Rect { x: 875, y: 658, w: 250, h: 84 });
        assert_eq!(full, RelicLabel { right: 1106, top: 503, vaulted: true, plat: Some(12) });
        let half = at(Rect { x: 437, y: 329, w: 126, h: 42 });
        assert_eq!((half.right, half.top), (553, 252));
    }

    #[test]
    fn a_refined_relic_gets_no_price_and_an_unremarkable_one_no_label() {
        let name = Rect { x: 875, y: 658, w: 250, h: 84 };
        let radiant = card(Refinement::Radiant, name);
        let both = label(&radiant, "", |_| true, |_| Some(12)).unwrap();
        assert_eq!((both.vaulted, both.plat), (true, None));
        assert_eq!(label(&radiant, "", |_| false, |_| Some(12)), None);
        assert_eq!(label(&card(Refinement::Intact, name), "", |_| false, |_| None), None);
    }

    #[test]
    fn a_card_whose_corner_is_out_of_view_gets_no_label() {
        let at = |y| label(&card(Refinement::Intact, Rect { x: 875, y, w: 250, h: 84 }), "", |_| true, |_| None);
        assert!(at(427).is_some(), "top row, not scrolled");
        assert!(at(380).is_none());
    }

    #[test]
    fn a_cover_spans_its_labels_and_nothing_more() {
        let Ok(font) = wf_overlay::load_font() else { return };
        let at = |right, top| RelicLabel { right, top, vaulted: true, plat: Some(12) };
        let cover = cover(&[at(300, 270), at(2000, 1080)], (1920, 40), 1.0, &font);
        assert_eq!((cover.x, cover.y), (1920 + 150, 40 + 270));
        assert_eq!((cover.canvas.width, cover.canvas.height), (1850, 870));
        assert!(cover.canvas.buf.iter().any(|b| *b != 0));
    }
}
