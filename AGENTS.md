# Desktop Automation

Follow the public contracts in the crate READMEs and in the doc comments.

Portable modules hold values, codecs and deterministic policy, and compile without `native`. The
`macos` and `windows` modules hold native resources and effects. Applications own product policy,
permission prompts, storage and UI. Never ask for a permission in these crates.

Installed applications hold saved requests. Keep the identifiers in
[catalog.json](crates/desktop-actions/src/catalog.json), the envelope version and the field names,
such as `screen` in a placement request.

Report an accepted request as accepted, not as finished. Check the identity of a process or window
again before each effect.

Use `mise run check`. It lints the code of every platform but tests only the current one. Report which
platforms you ran. Run the programs in [acceptance](acceptance) and the probes in `examples` only in
an isolated desktop that you own, never on a desktop in use.

Use Git revisions during development. Create version tags and releases only when asked. Before a
release, the `window-management` version in `Cargo.toml` has to be on crates.io. Then update the
version in `Cargo.toml` and `Cargo.lock`, commit to `main` and push a matching tag such as `v0.2.0`.
The Release workflow publishes it.

Write maintained code, comments and documentation in English.
