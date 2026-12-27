//! Local diagnostics for the latest overlay run.
use crate::cache;
use serde::{Deserialize, Serialize};

const FILE: &str = "overlay-session.json";
const LIMIT: usize = 20;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub started: u64,
    pub scanner: String,
    pub window: Option<(u32, u32)>,
    pub world_online: Option<bool>,
    pub startup_ms: Option<u64>,
    pub screens: u64,
    pub cards: u64,
    pub priced: u64,
    pub recent: Vec<Observation>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Observation {
    pub at: u64,
    pub first_ms: u64,
    pub settled_ms: u64,
    pub cards: Vec<(String, Option<u32>)>,
    pub suggested: Option<String>,
}

impl Session {
    pub fn start() {
        let session = Self {
            started: cache::now_unix(),
            scanner: "Starting".into(),
            ..Default::default()
        };
        if let Err(e) = cache::save_blob(FILE, &session) {
            tracing::warn!("saving overlay diagnostics: {e:#}");
        }
    }

    pub fn latest() -> Option<Self> {
        cache::load_blob(FILE).map(|entry| entry.value)
    }

    pub fn update(change: impl FnOnce(&mut Self)) {
        if let Err(e) = cache::Store::open().and_then(|store| {
            store.update(FILE, |s| {
                change(s);
                true
            })
        }) {
            tracing::warn!("updating overlay diagnostics: {e:#}");
        }
    }

    pub fn observe(&mut self, screen: Observation) {
        self.screens += 1;
        self.cards += screen.cards.len() as u64;
        self.priced += screen.cards.iter().filter(|(_, p)| p.is_some()).count() as u64;
        self.recent.insert(0, screen);
        self.recent.truncate(LIMIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_outlive_recent_history() {
        let mut session = Session::default();
        for at in 1..=21 {
            session.observe(Observation {
                at,
                first_ms: 2,
                settled_ms: 80,
                cards: vec![("a".into(), Some(1)), ("b".into(), None)],
                suggested: None,
            });
        }
        assert_eq!(
            (session.screens, session.cards, session.priced),
            (21, 42, 21)
        );
        assert_eq!(session.recent.len(), LIMIT);
        assert_eq!(session.recent.last().unwrap().at, 2);
    }
}
