# `wf-lite` is the only program, and there is only one way to build it

The app is only ever used by launching `wf-lite`. Two things supported other
uses, and both are removed:

- **The standalone `wf-tray` and `wf-browse` programs.** `wf-lite` runs both as
  libraries. This supersedes the part of
  [ADR-0002](0002-browse-gui-is-a-standalone-binary.md) that made the browse
  window its own binary. It is still its own window, in its own process and
  crate.
- **The `mem-scan`, `ocr` and `grid-scan` cargo features.** The first two were
  already on by default
  ([ADR-0016](0016-mem-scan-is-default-compiled-not-opt-in.md),
  [ADR-0017](0017-ocr-is-default-compiled-not-opt-in.md)), and were kept only so
  that tests and CI could build without them, which CI never did. Leaving out
  `mem-scan` didn't leave out the memory-reading code either, since `wf-browse`
  always linked it.

## Consequences

- Every build needs the Tesseract and Leptonica headers and `clang`.
- Consent is unchanged: memory is only read when the player asks for it
  (ADR-0013), and never because of how the app was built.
