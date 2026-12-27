# Commands

Everything is one binary, `wf-lite`. `wf-lite help` prints this list too.

The tray, overlay and browser each run once per user in the same runtime
directory. Repeating `wf-lite` or `wf-lite tray` exits successfully if the
tray is already running. `wf-lite settings` selects Settings in the existing
browser. `wf-lite browse` keeps the current browsing tab or returns from
Settings to Now. The desktop controls whether the window receives focus.

Locks release automatically on exit or crash. Overlay shortcuts and one-off
commands still work while the app is running.

```
wf-lite                    # start the tray (same as `wf-lite tray`)
wf-lite status             # live Void Fissures
wf-lite <market_slug>      # price an item, e.g. `wf-lite mirage_prime_set`
wf-lite relics <codes…>    # owned-relic guide: unmastered rewards + prices
wf-lite mastery-plan       # unmastered primes + which owned relics drop them
wf-lite tray               # tray companion: waits for the game, runs the overlay
wf-lite overlay            # show the live overlay (live fissures + relic picker)
wf-lite browse             # open the window: what to run, finish and sell now, and tabs for everything else
wf-lite settings           # the same window, opened on its Settings tab
wf-lite toggle             # show/hide a running overlay (also: show / hide)
wf-lite copy               # copy the current best-pick reward (name + plat) to the clipboard
wf-lite capture [out.png]  # capture the Warframe window to a PNG
wf-lite relic [names…]     # evaluate reward names → matched item + plat
wf-lite relic-scan         # capture the reward screen, OCR the names, rank them — see docs/ocr.md
wf-lite detect-account     # auto-detect your account id from EE.log, else game memory (verified)
wf-lite set-account <id>   # save your account id for mastery lookup
wf-lite mastery [id]       # report your mastered-item count
wf-lite logstats           # parse whole EE.log history, report coverage/events
wf-lite logwatch           # follow EE.log live, print recognized events
wf-lite mem-scan           # read live Foundry/relic/equipment state — see docs/mem-scan.md
```
