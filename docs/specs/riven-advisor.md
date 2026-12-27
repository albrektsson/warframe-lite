# Riven advisor

The Rivens tab ranks each owned copy separately. This supersedes the original
[weapon-level verdict](riven-browse-tab.md). All recommendations are read-only.

## Reading a grade

Potential estimates how much a weapon can benefit from critical and status
bonuses. For each known attack, divide crit chance in percentage points times
(crit multiplier minus one) by 40. Divide status chance in percentage points by
40. Clamp each result to 0–1. The higher result contributes up to 65 points
and the other contributes up to 35. Auto selects the highest score in the
family and can assume an Incarnon upgrade the player has yet to unlock.
Expand any copy to pin a variant and attack for the whole family.

These weights are local heuristics. Damage per second, unique mechanics,
builds, player votes and popularity are outside the model. A weapon can excel
in ways the grade misses. The separate 2025 usage percentage describes the
variant's share of its weapon category across all mastery ranks.

Roll grades average the positive stat weights in
[`riven_advisor.rs`](../../crates/wf-relic/src/riven_advisor.rs). Crit and
status weights depend on the selected attack. Paired crit bonuses can add
six points. Penalties vary by stat. A zoom penalty can be useful, while losing
multishot costs 42 points. When local catalogue data supports it, each stat's
deviation from its nominal strength adjusts its weight by up to five points.
The expanded row shows the individual contributions. Missing magnitudes
or unsupported tags lead to Review. The grade boundaries are S at 90, A at
75, B at 60, C at 40 and D below 40.

[DE Hotfix 44.1.3](https://forums.warframe.com/topic/1529796-iceblade-of-narin-the-icebind-hotfix-4413/)
standardized the multiplier at 1.2. The decoder and nominal roll calculations
use that value even with older catalogues. Rank 8 estimates scale the stored
rounded bonus by 9 divided by the current rank plus one. Existing scans retain
their original values. Scans from before the rework may need refreshing.

## Decisions and trade data

- Excellent requires a roll of at least 90 and potential of at least 75.
  Keep requires a roll of at least 65.
- A weaker roll with potential of at least 75 gets Reroll. For other known
  setups, Sell requires the historical median to reach the sale target
  (100 platinum by default). Check the exact roll before trading.
- Dissolve candidates are opt-in. The roll must be below 35, every known
  setup below 40, and both the historical median and the listing median
  and 90th percentile below the low threshold (15 platinum by default).
  The check needs fresh data, at least five listings, relative popularity
  at most three, and no price conflict. Other cases get Review.

[WarframeStat](https://hub.warframestat.us/riven/data) supplies historical
PC medians through one cached weekly request to `/pc/rivens`. The advisor
matches weapon, category and reroll state. DE describes
[relative trade popularity](https://forums.warframe.com/topic/1077490-riven-trading-toolbuilders-phase-1/page/6/)
separately from volume. The listing median combines recent direct asks and
top bids from warframe.market. A separate comparison requires five direct
asks matching the same stat names, signs and reroll state. It ignores rank,
magnitude, polarity and mastery requirement. None of these figures prices
the specific owned roll.

Visible copies share one lookup per weapon through the existing queue and
six-hour cache. Older cache entries gain medians and comparable offers at
normal expiry. Action filters reflect the data already loaded. Use All and
scroll to load more listings.

## Updating the bundled profiles

The 2026-12-27 snapshot uses [WFCD warframe-items](https://github.com/WFCD/warframe-items/tree/master/data/json)
and [Digital Extremes usage statistics](https://www.warframe.com/en/community/stats).
Save Primary.json, Secondary.json, Melee.json, Arch-Gun.json and Arch-Melee.json
from that directory alongside [the 2025 download](https://www-static.warframe.com/repos/WarframeUsageData2025.json)
named usage.json. Run `python3 crates/wf-relic/data/weapon_profiles.py DIR`
and review the JSON diff. The app needs no profile requests.

The generator keeps the first attack and first Incarnon form where available.
It groups common variant prefixes and suffixes when a matching base exists.
Modular weapons without reliable attack stats remain ungraded. Update the
year in the UI when changing the usage dataset.
