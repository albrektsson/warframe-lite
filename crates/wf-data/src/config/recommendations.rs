use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, RwLock};

static ACTIVE: LazyLock<RwLock<Recommendations>> = LazyLock::new(RwLock::default);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recommendations {
    pub platinum_first: bool,
    pub mastery_percent: u32,
    pub pinned_percent: u32,
    pub random_percent: u32,
    pub squad_plat: u32,
    pub squad_copies: u32,
}

impl Default for Recommendations {
    fn default() -> Self {
        Self {
            platinum_first: false,
            mastery_percent: 80,
            pinned_percent: 10,
            random_percent: 10,
            squad_plat: 40,
            squad_copies: 3,
        }
    }
}

impl Recommendations {
    pub fn mastery() -> Self {
        Self {
            mastery_percent: 50,
            pinned_percent: 5,
            random_percent: 5,
            ..Self::default()
        }
    }

    pub fn platinum() -> Self {
        Self {
            platinum_first: true,
            mastery_percent: 100,
            ..Self::default()
        }
    }

    pub fn active() -> Self {
        *ACTIVE.read().unwrap_or_else(|p| p.into_inner())
    }

    pub fn apply(self) {
        *ACTIVE.write().unwrap_or_else(|p| p.into_inner()) = self.normalized();
    }

    pub(super) fn normalized(mut self) -> Self {
        self.mastery_percent = self.mastery_percent.min(100);
        self.pinned_percent = self.pinned_percent.clamp(1, 100);
        self.random_percent = self.random_percent.clamp(1, 100);
        self.squad_plat = self.squad_plat.clamp(1, 500);
        self.squad_copies = self.squad_copies.min(20);
        self
    }

    pub fn random_chance(self) -> f32 {
        self.random_percent as f32 / 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_settings_keep_balanced_defaults_and_bound_percentages() {
        let settings: Recommendations =
            toml::from_str("pinned_percent = 0\nrandom_percent = 150").unwrap();
        assert_eq!(
            settings.normalized(),
            Recommendations {
                pinned_percent: 1,
                random_percent: 100,
                ..Default::default()
            }
        );
    }
}
