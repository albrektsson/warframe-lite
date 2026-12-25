//! The cards last read off a grid, and whether they are still where they were.

use image::RgbaImage;

use crate::{crop_rect, Rect};

/// How much of a name's ink may differ between two frames of the same card.
/// Next to nothing does, but what moves behind a see-through card can add some;
/// a neighbouring name ("Neo N11" for "Neo N12") differs by about a tenth.
const MAX_CHANGED: f32 = 0.08;

/// A card whose name resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card<T> {
    pub key: T,
    /// Its name's crop, which places the whole card.
    pub name: Rect,
}

/// The cards on screen, gathered over one or more frames of the same view.
#[derive(Debug, Clone)]
pub struct CardsInView<T> {
    cards: Vec<(Card<T>, Vec<bool>)>,
    reads: u32,
}

impl<T: PartialEq> CardsInView<T> {
    /// The cards read from `image`. `None` if there aren't any.
    pub fn new(image: &RgbaImage, cards: Vec<Card<T>>) -> Option<Self> {
        let cards: Vec<_> = cards.into_iter().map(|c| { let ink = ink(image, &c.name); (c, ink) }).collect();
        (!cards.is_empty()).then_some(Self { cards, reads: 1 })
    }

    pub fn cards(&self) -> impl Iterator<Item = &Card<T>> {
        self.cards.iter().map(|(card, _)| card)
    }

    /// How many frames of this view have been read.
    pub fn reads(&self) -> u32 {
        self.reads
    }

    /// Whether `image` still shows these cards in these places. A few may look
    /// different, e.g. under the mouse pointer.
    pub fn still_in(&self, image: &RgbaImage) -> bool {
        let same = self.cards.iter().filter(|(card, before)| is_same(before, &ink(image, &card.name))).count();
        same * 3 >= self.cards.len() * 2
    }

    /// Add what another read of the same view, `image`, found: cards missed
    /// before join, and those read before stay even if missed now. Returns
    /// `false`, leaving this as it was, if the two contradict each other.
    pub fn read_again(&mut self, image: &RgbaImage, cards: Vec<Card<T>>) -> bool {
        let same_place = |a: &Rect, b: &Rect| a.x.abs_diff(b.x) < a.w / 2 && a.y.abs_diff(b.y) < a.h / 2;
        let known = |c: &Card<T>| self.cards.iter().find(|(k, _)| same_place(&k.name, &c.name));
        if cards.iter().any(|c| known(c).is_some_and(|(k, _)| k.key != c.key)) {
            return false;
        }
        let new: Vec<_> = cards.into_iter().filter(|c| known(c).is_none()).collect();
        self.cards.extend(new.into_iter().map(|c| { let ink = ink(image, &c.name); (c, ink) }));
        self.reads += 1;
        true
    }
}

fn ink(image: &RgbaImage, rect: &Rect) -> Vec<bool> {
    let pre = wf_ocr::Preprocess { scale: 1, threshold: 140, light_text: true };
    wf_ocr::preprocess(&crop_rect(image, rect), pre).pixels().map(|p| p.0[0] == 0).collect()
}

fn is_same(before: &[bool], now: &[bool]) -> bool {
    if before.len() != now.len() {
        return false;
    }
    let count = |f: fn(bool, bool) -> bool| before.iter().zip(now).filter(|(a, b)| f(**a, **b)).count() as f32;
    count(|a, b| a != b) <= MAX_CHANGED * count(|a, b| a || b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACES: [Rect; 3] = [
        Rect { x: 0, y: 10, w: 60, h: 20 },
        Rect { x: 100, y: 10, w: 60, h: 20 },
        Rect { x: 200, y: 10, w: 60, h: 20 },
    ];

    /// Three cards named by different patterns, shifted down by `scroll`.
    fn frame(names: [u32; 3], scroll: u32) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(300, 60, image::Rgba([10, 10, 10, 255]));
        for (place, name) in PLACES.iter().zip(names) {
            for x in (0..60).filter(|x| x % name == 0) {
                (15..25).for_each(|y| img.put_pixel(place.x + x, y + scroll, image::Rgba([240, 240, 240, 255])));
            }
        }
        img
    }

    fn cards(keys: &[&'static str]) -> Vec<Card<&'static str>> {
        keys.iter().zip(PLACES).map(|(key, name)| Card { key: *key, name }).collect()
    }

    #[test]
    fn a_view_lasts_until_the_list_scrolls() {
        let view = CardsInView::new(&frame([2, 3, 5], 0), cards(&["a", "b", "c"])).unwrap();
        assert!(view.still_in(&frame([2, 3, 5], 0)));
        assert!(view.still_in(&frame([2, 3, 7], 0)), "one card highlighted");
        assert!(!view.still_in(&frame([2, 3, 5], 4)), "scrolled a little");
        assert!(!view.still_in(&frame([3, 5, 7], 0)), "scrolled by whole rows");
        assert!(!view.still_in(&RgbaImage::new(300, 60)), "screen closed");
        assert!(!view.still_in(&RgbaImage::new(100, 60)), "window resized");
    }

    #[test]
    fn reads_of_one_view_add_up_but_never_contradict() {
        let img = frame([2, 3, 5], 0);
        let mut view = CardsInView::new(&img, cards(&["a", "b"])).unwrap();
        assert!(view.read_again(&img, cards(&["a"])));
        assert!(view.read_again(&img, cards(&["a", "b", "c"])));
        assert_eq!(view.cards().map(|c| c.key).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(view.reads(), 3);
        assert!(!view.read_again(&img, cards(&["a", "x"])));
        assert_eq!(view.cards().count(), 3);
    }

    #[test]
    fn no_cards_is_no_view() {
        assert!(CardsInView::<&str>::new(&frame([2, 3, 5], 0), Vec::new()).is_none());
    }
}
