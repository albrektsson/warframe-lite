# warframe-lite

[![CI](https://github.com/albrektsson/warframe-lite/actions/workflows/ci.yml/badge.svg)](https://github.com/albrektsson/warframe-lite/actions/workflows/ci.yml)
[![CodeQL](https://github.com/albrektsson/warframe-lite/actions/workflows/github-code-scanning/codeql/badge.svg)](https://github.com/albrektsson/warframe-lite/actions/workflows/github-code-scanning/codeql)

A Linux-native companion for [Warframe](https://www.warframe.com/), without
Overwolf. Built for KDE Plasma (Wayland) with the game running under Steam Proton.

- **Reward picker:** ranks the relic rewards on screen by live platinum price and
  marks the Primes you have already mastered.
- **Void Fissures:** a live, filterable list on top of the game.
- **Your collection:** which of your relics still drop something you need, and what
  your relics, Prime Parts and rivens are worth.

<p align="center">
  <img src="docs/img/overlay-fissures.png" alt="Live Void Fissures overlay panel" width="49%">
  <img src="docs/img/overlay-relic-picker.png" alt="Relic reward picker overlay panel" width="49%">
</p>

## Install

Install the [build dependencies](docs/ocr.md#building), then:

```
git clone https://github.com/albrektsson/warframe-lite.git
cd warframe-lite
packaging/install.sh
```

Start `wf-lite` from your application menu or a terminal. It sits in the tray and
shows the overlay when the game starts. Launching it again keeps the existing
tray. Browse and Settings share one window, so reopening either asks the
desktop to bring that window forward.

To update, pull and run the script again. Use `--uninstall` to remove it.

## How it reads your inventory

By default it only reads the game's log file (`EE.log`) and what is on your
screen. It learns what you own as you scroll through your relics or Prime Parts.

**Scan Memory** is optional and gets everything at once. When you click it:

1. It searches the running game's memory for your account id and the session token
   the game got when you logged in. It never writes to the game's memory.
2. It sends those two to Digital Extremes' own server, `api.warframe.com`, and gets
   your inventory back. If that fails, it tries their `mobile.warframe.com`.
3. It saves your relics, Prime Parts and rivens on your computer, and forgets the
   token.

What that means for you:

- **It only happens when you ask.** There is no background scan, and at most one
  inventory request every 30 minutes.
- **The token goes only to Digital Extremes**, over HTTPS. It is never saved or
  shown. Your password is never involved.
- **It is not an approved API.** The server is official, but this use of it is not
  documented or endorsed, and the request identifies itself as a web browser. We
  found [no evidence of bans](docs/research/memory-reading-ban-risk-and-prior-art.md)
  for tools that only read, but nobody can promise there is no risk.

**Detect account id** looks in the log first. If the id isn't there, it reads it from
memory the same way, but drops the token without using it.

Linux may block memory reading until you [allow it](docs/mem-scan.md#cap_sys_ptrace).
The code is in [`process.rs`](crates/wf-mem/src/process.rs) (reading memory) and
[`inventory.rs`](crates/wf-mem/src/inventory.rs) (the request).

## What it connects to

| Server | Run by | Used for |
|---|---|---|
| `api.warframe.com`, `mobile.warframe.com` | Digital Extremes | Fissures, Scan Memory, Detect account id, and mastery |
| `origin.warframe.com`, `content.warframe.com` | Digital Extremes | Names of fissure locations |
| `api.warframestat.us` | Community (WFCD) | Riven statistics |
| `api.warframe.market` | warframe.market | Item and Riven weapon catalogues, prices and auction searches |
| `raw.githubusercontent.com` | Community (WFCD), on GitHub | Item and relic data |

Use [Settings → Warframe.market API](docs/advanced-setup.md#warframemarket-api)
to monitor market usage, reduce requests or use only cached market data.

Nothing is sent to this project. Mastery is only looked up once you have set an
account id. Detect account id checks the ids it finds against Digital Extremes'
public player profiles.

## More

[Setup and configuration](docs/advanced-setup.md) ·
[Commands](docs/commands.md) ·
[Memory scan](docs/mem-scan.md) ·
[Riven advisor](docs/specs/riven-advisor.md) ·
[Screen reading](docs/ocr.md) ·
[Design](docs/PLAN.md) ·
[Contributing](AGENT.md)

## License

MIT, see [`LICENSE`](LICENSE). Built with AI assistance; use it at your own risk.

Unofficial, and not affiliated with or endorsed by Digital Extremes. *Warframe* and
the bundled game icons belong to **Digital Extremes Ltd.** The riven polarity icons
come from [WFCD/genesis-assets](https://github.com/WFCD/genesis-assets) (Apache 2.0,
see [ADR-0019](docs/adr/0019-bundled-polarity-icons-sourced-from-wfcd.md)).
