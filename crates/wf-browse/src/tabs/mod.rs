//! One module per tab. Each keeps its own controls' state in a small struct
//! whose `rows` method turns the loaded data into exactly what the tab lists —
//! filtered, sorted, no egui involved — and a `BrowseApp` method that draws it.

pub(crate) mod buy_or_farm;
pub(crate) mod ducats;
pub(crate) mod farm;
pub(crate) mod home;
pub(crate) mod mastery;
pub(crate) mod now;
pub(crate) mod owned;
pub(crate) mod placement;
pub(crate) mod primes;
pub(crate) mod relic_plan;
pub(crate) mod relic_value;
pub(crate) mod rivens;
pub(crate) mod sell;
