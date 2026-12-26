//! One module per tab. Each keeps its own controls' state in a small struct
//! whose `rows` method turns the loaded data into exactly what the tab lists,
//! filtered and sorted, no egui involved; and a `BrowseApp` method that draws it.

pub(crate) mod now;
pub(crate) mod parts;
pub(crate) mod placement;
pub(crate) mod primes;
pub(crate) mod relics;
pub(crate) mod rivens;
pub(crate) mod settings;
