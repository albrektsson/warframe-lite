# Riven advisor

The Rivens tab ranks each owned copy separately. This supersedes the original
[weapon-level verdict](riven-browse-tab.md). All recommendations are read-only.

## Choosing a build and comparing copies

Expand a Riven and pick its setup and build. The choices apply to all copies
in the family and persist in the local configuration. Auto selects the
highest calculated potential and a build based on the weapon and attack.
Check that the selected form and components match the weapon you use.

The build changes how the advisor scores bonuses and penalties. A melee
combo build favors speed and duration, while heavy attacks favor initial
combo. Non-critical Attrition is an explicit choice on Phenmor, Felarx and
Laetum. It rewards reduced critical chance. Only select it if your evolution
benefits from non-critical hits. The suggested targets and possible negative
are examples for the selected build.

Open **Compare all copies** on a weapon with duplicates to compare every
owned roll, including copies hidden by filters. The table highlights the
highest score and aligns each stat at estimated rank 8. A dash indicates a
missing stat or unavailable estimate.

## Community tiers and Kuva

In **Advisor settings → Community tiers**, paste a two-column list from a
spreadsheet or enter your own rankings. For example, a list could contain

```csv
Weapon,Tier
Strun,S
Strun Prime,A
```

Use S, A, B, C, D or F. Names are case-insensitive. Merge updates matching
names and keeps the other saved grades. Invalid rows or duplicate names
reject the whole import. An exact variant takes precedence over its family.
The app does not download votes. The Community tier sort places unranked
weapons last.

Sort by **Kuva** to see reroll candidates first. Priority averages room
for improvement (100 minus the roll score) and weapon potential. Where an
imported tier exists, the advisor first averages potential with its tier
score (100, 85, 65, 45, 25 or 0). This ranks opportunities. It does not
predict the number of cycles or Kuva needed to improve a roll.

## Reading a grade

Potential estimates how much a weapon can benefit from critical and status
bonuses. For each known attack, divide crit chance in percentage points times
(crit multiplier minus one) by 40. Divide status chance in percentage points by
40. Clamp each result to 0–1. The higher result contributes up to 65 points
and the other contributes up to 35. Auto selects the highest score in the
family and can assume an Incarnon upgrade the player has yet to unlock.
Expand any copy to pin a variant and attack for the whole family.

Potential is a local heuristic independent of builds, community tiers and
usage. It excludes damage per second and special mechanics. A weapon can excel
in ways the grade misses. The separate 2025 usage percentage describes the
variant's share of its weapon category across all mastery ranks.

Roll grades average the positive stat weights in
[`riven_advisor.rs`](../../crates/wf-relic/src/riven_advisor.rs). Crit and
status weights depend on the selected attack.
[Build rules](../../crates/wf-relic/src/riven_build.rs) adjust the roll score
for selected mechanics including held fire, charged shots, slow reloads,
single-round magazines and Incarnon modes. Paired crit bonuses can add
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
- A weaker roll with potential of at least 75 or an imported S or A gets Reroll. For other known
  setups, Sell requires the historical median to reach the sale target
  (100 platinum by default). Check the exact roll before trading.
- Dissolve candidates are opt-in. The roll must be below 35, every known
  setup below 40, and both the historical median and the listing median
  and 90th percentile below the low threshold (15 platinum by default).
  The check needs fresh data, at least five listings, relative popularity
  at most three, and no price conflict. A tier of C or higher or a comparable
  upper range reaching the threshold blocks this suggestion. Other cases get Review.

[WarframeStat](https://hub.warframestat.us/riven/data) supplies historical
PC medians through one cached weekly request to `/pc/rivens`. The advisor
matches weapon, category and reroll state. DE describes
[relative trade popularity](https://forums.warframe.com/topic/1077490-riven-trading-toolbuilders-phase-1/page/6/)
separately from volume. The listing median combines recent direct asks and
top bids from warframe.market.

### Estimates and local history

Price sorting uses the estimated asking price first, followed by matching
historical PC sales and finally the listing median. The estimate uses recent
direct asks in the same reroll state. Three or more matching sets of signed
stats give an exact stat match. Otherwise the advisor needs five offers
with the same number of bonuses, the same penalties and at least two shared
bonuses. The median and middle range ignore magnitudes, rank, polarity and
mastery requirement. Actual trades can differ substantially.

Confidence measures the amount and spread of comparable data. Partial
matches, fewer than five offers, or an upper quartile over twice the lower
give low confidence. Ten exact matches with an upper quartile at most 1.5
times the lower give higher confidence. Other cases are moderate.

Listing history retains up to 30 observed UTC days per weapon and platform
in the existing local price cache. A successful refresh with at least five
price signals replaces that day's median. Missing days stay empty. Chart
bars show listing medians and include top bids. Clearing the price cache
also clears history.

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

The generator keeps the first attack, charged shots and the first Incarnon
form where available. It groups common variant prefixes and suffixes when a
matching base exists. Update the year in the UI when changing usage data.

The [Kitgun](https://warframe-tracker.com/builders/kitgun/) and
[Zaw](https://warframe-tracker.com/builders/zaw/) component tables supply
representative loader and link adjustments for the six chambers and eleven
strikes. Grip damage, speed and magazine differences are outside the
component model. Select a preset with the appropriate crit and status
offsets. Auto cannot infer installed parts from the Riven.
