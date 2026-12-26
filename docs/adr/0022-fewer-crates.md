# A crate needs a reason that a module doesn't cover

Everything ends up in one program
([ADR-0021](0021-wf-lite-is-the-only-program-and-build.md)), so splitting it into
twelve crates mostly added manifests. Six of them became modules:

| Was | Now |
|---|---|
| `wf-tray`, `wf-capture`, `wf-log` | `tray`, `capture` and `ee_log` in `wf-lite` |
| `wf-cache`, `wf-config` | `cache` and `config` in `wf-data` |
| `wf-gridscan` | `gridscan` in `wf-ocr` |

The other six stay crates, each for its own reason: `wf-relic` is logic to test
without a window or the game, `wf-mem` keeps everything that reads the game's
memory in one place to audit, `wf-ocr`, `wf-browse` and `wf-overlay` isolate heavy
dependencies, and `wf-data` is what the others share.

Older ADRs and research notes use the old names.
