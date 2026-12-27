# Advanced setup

Everything past "build it and run `wf-lite`" — running without the tray, a
desktop launcher, mastery badges, mem-scan, hotkey binding, and the full
configuration reference.

## Desktop launcher

`packaging/install.sh` (see the README) already installs the desktop
shortcut and icon, so `wf-lite` (tray mode) appears in your application
launcher. To do it by hand instead:

```
install -Dm644 packaging/warframe-lite.desktop ~/.local/share/applications/warframe-lite.desktop
install -Dm644 packaging/warframe-lite.svg ~/.local/share/icons/hicolor/scalable/apps/warframe-lite.svg
```

Two pitfalls the script handles for you:

- **"Could not find the program 'wf-lite'"**: desktop sessions such as
  Plasma often don't have `~/.local/bin` on `PATH`. Change the installed
  file's `Exec=wf-lite` to the full path, e.g. `Exec=/home/you/.local/bin/wf-lite`.
- **Grey placeholder icon**: a stale `~/.local/share/icons/hicolor/icon-theme.cache`
  (often left by Wine/Steam) hides the new icon. Rebuild it with
  `gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor`, then
  `kbuildsycoca6` on KDE.

## Running without the tray

Prefer no tray icon? Start the overlay directly instead — either in a
terminal:

```
wf-lite overlay
```

or from Warframe's Steam launch options:

```
wf-lite overlay & %command%
```

`wf-lite overlay` polls up to 30s for the game window, then anchors the
panel to its top-right corner (correct in fullscreen *and*
borderless-windowed).

## Prime completion advisor

In **Primes**, choose **One part left** to find builds with exactly one
confirmed missing copy. If a blueprint needs two barrels and you own one,
that counts as one left. The filter excludes unknown part counts.

Expand a Prime to compare the cost of buying each missing part with the
best single roll from your scanned relics. Click a relic to open its
refinement details. The Radiant share percentage assumes four players
open that same relic at Radiant and you take one matching reward.

**One drop saves** compares the cheapest purchase before and after a
successful drop. For example, if missing parts cost 60p and the set costs
50p, finding a 20p part leaves 40p to buy and saves 10p. This excludes
the cost of relics and Void Traces. Savings stay hidden while counts or
prices are pending.

## Void Trace advisor

Expand a row in **Relics** and select the starting copy. The advisor uses
the current refinement filter when possible, otherwise the lowest refinement
you own. If no copy has been scanned, it assumes Intact.

Each row shows the additional Void Traces needed, the chance of a rare
reward, the chance of a part you still need for mastery, and the average
platinum value of a single roll. Other players’ rewards are excluded.

The two recommendations compare the gain over your starting copy per trace.
They can differ when you need a common drop but the rare sells for more.
Ties favor the cheaper upgrade. If nothing improves, keep your traces.
Missing mastery or prices leave the corresponding recommendation blank.

## Mastery badges

The relic reward picker highlights primes you've already mastered with a
mastery emblem, once it knows your account id. Detect it from the game log
(scraped and verified against the public profile, so it can't pick a
squadmate):

```
wf-lite detect-account
```

The id only appears in the log after some activity (a relic crack in a
squad, a Duviri race). When the log doesn't have it yet, `detect-account`
falls back to reading it from the running game's memory (a local read only —
nothing is sent to DE's inventory endpoint; see [mem-scan.md](mem-scan.md)
for the permission it needs) and verifies it the same way. If neither finds
it, set it manually — find it at `warframe.com/api/user-data`:

```
wf-lite set-account <id>
```

The running overlay checks for saved account changes every second. Both the
reward screen and relic picker use the updated mastery. The browser and
overlay recheck the daily profile cache every minute while an account is set.
Changing the account does not switch the locally saved inventory.

Once the browser finishes loading, it checks local inventory files every
second. New scans appear even while the Fissure service is unavailable.

## mem-scan

`wf-lite mem-scan` reads Foundry/relic/equipment state straight out of the
running game's own memory (read-only) instead of via OCR. It needs a
one-time grant so the binary can read another process's memory:

```
sudo setcap cap_sys_ptrace=+ep /path/to/wf-lite
```

See [docs/mem-scan.md](mem-scan.md) for the alternative `ptrace_scope` grant
and the full consent model.

## Hotkey binding

The overlay is click-through and can't grab a global key itself, so bind
hotkeys through KDE instead (System Settings → Shortcuts → Add Custom →
Command):

- **Hide/show the overlay** — bind a custom shortcut to `wf-lite toggle` (or
  `wf-lite hide` / `wf-lite show`). The running overlay listens on a control
  socket and shows/hides instantly.
- **Copy the current reward** — bind a custom shortcut to `wf-lite copy` to
  copy the currently-displayed best-pick reward's name and plat price (e.g.
  `Mirage Prime Systems 45p`) to the clipboard, ready to paste into
  Warframe's trade chat. Needs `wl-clipboard` ≥ 2.3.0 for
  `ext-data-control-v1` support on KWin ≥ 6.5 — older packaged versions (e.g.
  Fedora/Debian/Ubuntu's stock 2.2.1) may hit `wl-copy`'s own documented
  popup-surface hang fallback instead of copying instantly. Override the
  binary with `WF_WL_COPY` if yours is named or pathed differently.

## Configuration reference

Config lives at `~/.config/warframe-lite/config.toml` (created on demand);
the `EE.log` path is auto-detected from the Steam Proton prefix but can be
overridden there. Network results (item catalogue, prices, mastered set) are
cached under `~/.cache/warframe-lite/`. Market catalogues and prices have a
platform prefix, such as `pc-items.json` and `pc-prices-v2.json`. The first
launch after upgrading needs a connection to fill these files. Older files
without a platform prefix stay on disk because their platform is unknown.

`wf-lite settings` opens the browse window on its **Settings** tab, to edit placement, opacity, and the fissure-panel
toggle, detect your account id, and help bind the KDE hotkey — all writing
the same `config.toml`. Settings sends placement changes to the running overlay.

### Warframe.market API

Open **Settings → Warframe.market API** to choose a mode and inspect usage.
You can also set the top-level `market_mode` in `config.toml` to
`"standard"`, `"conservative"` or `"offline"`. Saved changes apply to new
requests across the browser, overlay and CLI. Requests already sent can finish.

| Mode | Minimum time between requests | Minimum time between Riven searches | Background prewarming |
|---|---|---|---|
| Standard (default) | 500 ms | 7.5 seconds | One request every 3 seconds at most |
| Conservative | 1 second | 15 seconds | Off |
| Offline | No market requests | No market requests | Off |

All warframe.market requests, including auctions and catalogues, share
one budget and at most two simultaneous requests per local cache directory.
Other computers, users and unrelated tools on the same network have
independent budgets. These defaults leave room below the published
[developer limits](https://docs.warframe.market/docs/rules/overview/)
and [Terms of Service](https://warframe.market/tos).

**Offline** only affects warframe.market. Fissures, mastery, WFCD data and
other services still use the network. Fill the market catalogues once
online before using this mode. If the overlay started without an item
catalogue, restart it after reconnecting to enable reward matching.

| Lookup | Reuse cached result for |
|---|---|
| Reward screen | 30 minutes |
| Browsing Prime Parts, sets and rewards | 2 hours |
| Browsing relics and Riven valuations | 6 hours |
| Successful order book with no active buyers or sellers | At least 6 hours |
| Fissure prewarming | 12 hours |
| Relic grid labels | 24 hours |
| Item and Riven weapon catalogues | 7 days |

The overlay prioritizes reward cards and then the relic picker. Browser
prices come next, followed by Riven searches and prewarming. When new
fissure tiers become active, the overlay prewarms up to 12 distinct
reward prices per batch, starting with missing or oldest entries.
A detected reward screen pauses prewarming for at least 20 seconds.
Cached prices can remain visible during refreshes and outages.

The Settings panel shows shared request totals, the last minute of
activity, rate limits, and local browser cache usage. Shared counters and
cooldowns persist in `market/budget.json` under the cache directory.
The browser hit rate compares cache hits to hits plus requests in that
browser session. Ordinary UI redraws do not count as lookups.

- HTTP 429 pauses requests for 5, 15 or 30 minutes as limits repeat within
  an hour. A longer `Retry-After` takes precedence.
- HTTP 509 pauses requests for 5 minutes and limits the app to one
  concurrent request for 30 minutes.
- HTTP 403 suspends market access across restarts. Once access is restored,
  use **Resume market access** in Settings.
- Server errors and transport failures trigger increasing delays with
  random variation. During a pause the app uses available cached data.

### Recommendations

Open **Settings → Recommendations** to choose a preset or adjust individual
thresholds. **Balanced (reset)** restores the defaults below. The running
overlay checks for changes every second. The Now tab keeps its own goal selector.

```toml
[recommendations]
platinum_first = false
mastery_percent = 80
pinned_percent = 10
random_percent = 10
squad_plat = 40
squad_copies = 3
```

With Balanced, an unmastered reward worth at least 80% of the highest
price can win. **Mastery** lowers that threshold to 50% and both drop
chance thresholds to 5%. **Platinum** chooses the highest priced reward
and ranks eligible picker relics by their average value. Squad rules
still apply.

The pinned threshold controls when to focus on pinned Primes. The random
threshold controls when to recommend a mastery run with strangers. Save
a relic for a coordinated squad if its rare reward reaches the price
threshold or you need the rare and have at most the configured number of
copies. A Radiant relic with a needed rare is always worth saving.

### Overlay diagnostics and recent rewards

Expand this section in **Settings** to see the control socket status,
scanner readiness, game window size, initial load time, and latest fissure
refresh status. The local cache file `overlay-session.json` holds totals
and the latest 20 reward screens, including observed names, prices and
suggestions. It resets when the overlay starts. It contains no screenshots
or account IDs. The overlay cannot tell which reward you selected.

Timings start after OCR detects at least two rewards. The first update
uses the available prices. The settled time includes waiting for the
remaining cards to appear and for price requests to finish.

### Overlay placement

Warframe uses every screen corner for HUD and menu elements, so the
overlay's position and visibility are configurable under `[overlay]`:

```toml
[overlay]
anchor = "top-right"   # top-left | top-right | bottom-left | bottom-right
                       # | top | bottom | left | right | center
margin_x = 0.05        # 0.0 at the edge, 1.0 centered
margin_y = 0.05        # vertical inset, same scale
fissures = true        # false = reward-only: invisible until a relic reward screen
opacity = 1.0          # 1.0 = as-drawn, lower = more transparent (e.g. 0.7)
```
