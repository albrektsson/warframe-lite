# OCR / relic-grid scanning

The relic OCR features cover:

- The overlay's automatic reward picker (the 2–4 rewards ranked by plat
  price, mastery emblems) and owned-relic/Prime-Part grid scanning (the Void
  Relics screen, the in-mission relic picker, and the Inventory/Sell screen).
- Labels on the relic cards of the Void Relics screen and the relic picker:
  `VLT` for a vaulted relic, and its lowest warframe.market price. Refined
  relics get no price, since listings aren't told apart by refinement. In the
  picker, `BEST` marks the relic in view to run among strangers, ranked like
  the browse window's Now tab but by platinum if none has at least a 10% chance
  of a needed part. `RAD` marks the Radiant relic in view to use up when everyone
  brings a different one: the least valuable with nothing needed and no valuable
  rare drop. `SQUAD` marks those to save for a Radiant share. The labels go away
  while the list scrolls, and `wf-lite hide` hides them too.
- Relics are only read while the list is still, as a moving one is too blurred
  to trust. Pause about a second on each page.
- The `ocr`, `ocr-file`, `relic-file`, `relic-scan`, `relic-grid-file`, and
  `inventory-grid-file` CLI commands.

## Building

```
cargo build --release
```

Needs, at build time:

- `tesseract-devel`/`libtesseract-dev`-style headers
- `leptonica-devel`/`libleptonica-dev`-style headers
- `clang` (for the FFI bindgen step)

`wf-ocr` links `libtesseract`/`libleptonica` **in-process** via `leptess`
behind a small engine pool (see
[ADR-0008](adr/0008-link-libtesseract-via-a-pool-not-the-cli.md)) — it never
shells out to a `tesseract` CLI. The built binary needs those two shared
libraries present at *runtime*, not the CLI on `PATH`.

## Runtime libraries

| Distro | Command |
|---|---|
| Fedora | `sudo dnf install tesseract-libs tesseract-langpack-eng leptonica` |
| Arch | `sudo pacman -S tesseract tesseract-data-eng leptonica` |
| Debian / Ubuntu | `sudo apt install tesseract-ocr` (pulls in `libtesseract`/`libleptonica`) |
| Bazzite / atomic | `brew install tesseract` |

These packages happen to also ship the `tesseract` CLI binary, but wf-lite
never invokes it (ADR-0008). OCR and its tests require English language data.

Run `cargo test --test relic_grid_fixtures` to check both captured grids. The
tests use a temporary cache seeded with a snapshot of the WFCD relic names
in `tests/fixtures/ocr/relic-names.txt`. They work offline on a fresh install.

No packaged builds (Fedora/COPR, GitHub Releases, or otherwise) are
published pre-1.0 — build from source (see the root
[README](../README.md#install)). Packaging is deferred until after 1.0.
