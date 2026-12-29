# SDK development

Work on `main` and commit related changes together after verification. Preserve
published commits, consumer pins and unfinished work. Use Git commit revisions
for SDK development. Create version tags or releases only on request.

Keep shared values, codecs and deterministic policy in the portable Rust
crates. Keep native resources and effects in the platform adapters. Hosts own
product policy, permission prompts, persistence and UI. Keep the public crate
names independently installable from the workspace's Git revision.

Read the [README](README.md) and the relevant SDK guide before changing a
public contract. Use English for maintained documentation, comments and commits.
Keep public CI independent of private dependency credentials.

Run `mise run check` and the relevant [installed consumer plan](docs/DEVELOPMENT.md#independent-rust-consumers).
Exercise native effects only in owned, isolated fixtures. Keep user data and
existing VM, security and sharing settings intact. Report native execution
separately from builds and tests.
