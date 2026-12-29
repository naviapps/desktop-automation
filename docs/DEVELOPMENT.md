# Development and validation

Use the [pinned Rust toolchain](../rust-toolchain.toml), a host linker and mise
2026.10.15 or later. On macOS, use the Xcode developer tools and set
`DEVELOPER_DIR` to select Xcode when needed. Review [mise.toml](../mise.toml) and
run from the repository root.

```sh
mise trust mise.toml
mise install --include-task-tools
mise exec -- cargo fetch --locked
mise run check
```

`mise run check` runs Rust and document/config formatting checks, Clippy, tests,
unused dependency checks and GitHub Actions workflow lint.

The [SDK checks workflow](../.github/workflows/check.yml) runs `check-quality` on
Ubuntu, `check-source` on macOS 26 and 27, and x64 Rust workspace tests on Windows.
Push and pull request checks also verify Markdown links. A manual workflow run
includes the quality job when selecting all platforms.

For a smaller local pass, use `mise run check-source` for Rust or
`mise run check-quality` for document/config formatting, dependencies and workflows.
Use `mise run format` to format Rust sources, documents and configuration.
Use `mise run clean` to remove Cargo artifacts from `target`.
Use `mise tasks ls` to list the tasks.

## Independent Rust consumers

`mise run check-consumers` runs each independent Cargo consumer in portable,
macOS and Windows feature modes. The consumer workspace uses local SDK
dependencies and its own Cargo lockfile. Fetch that workspace's registry
dependencies before an offline run. `mise run check-distribution` also verifies
the macOS registry notice supplements.

```sh
mise exec -- cargo fetch --locked --manifest-path fixtures/consumers/rust/Cargo.toml
mise run check-consumers
```

Run one consumer directly with Cargo, for example:

```sh
mise exec -- cargo run --locked --offline \
  --manifest-path fixtures/consumers/rust/Cargo.toml \
  --package desktop-actions-consumer --features macos
```

The consumer graph check uses Cargo's normal dependency edges to verify
portable and platform-specific boundaries. Before registry publication, the
Git consumer check verifies a reviewed, accessible committed revision from
independent Cargo projects. The check reads each client's manifest and sources
from that commit, replaces local SDK paths with Git pins, and generates a fresh
lockfile for each project.

```sh
sh scripts/check-git-consumers.sh FULL_COMMIT_SHA
```

Use the native platform to verify native API linkage and the owned acceptance
gate below to exercise effects.

| Plan                | Consumer                                                                      | Coverage                                                                                      |
| ------------------- | ----------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| `actions`           | [Desktop Actions](../fixtures/consumers/rust/actions/src/main.rs)             | Portable plans and saved actions, typed native outcomes, macOS hotkey linkage                 |
| `applications`      | [Desktop Applications](../fixtures/consumers/rust/applications/src/main.rs)   | Shared-only identity, stale targets and resource cache, plus native queries and picker labels |
| `window-management` | [Window Management](../fixtures/consumers/rust/window-management/src/main.rs) | Shared-only geometry and display selection, plus native adapter queries                       |

The macOS `actions` consumer links hotkey registration and cleanup and looks
up a key's display text. Exercise live registration and event delivery in an
owned graphical session.

## macOS acceptance

Run native effects in an owned, isolated graphical guest. The
[Desktop Applications fixture guide](../fixtures/acceptance/applications/macos/README.md)
covers lifecycle, resources and cancellation of AppKit opening requests.

The [Window Management fixture](../crates/window-management-macos/examples/owned_window_list.rs)
checks window ordering, transparent overlap and fresh reads after closure.
The owned guest profile supplies an explicit opt-in, captured source commit,
source fingerprint and optional absolute artifact directory. For example, in
an owned [Kiseki VM Runner source snapshot](https://github.com/naviapps/kiseki-vm-runner/blob/main/docs/LOCAL-VERIFICATION.md)
map the verified runner metadata to the fixture inputs:

```sh
DESKTOP_AUTOMATION_OWNED_GUEST=1 \
DESKTOP_AUTOMATION_SOURCE_COMMIT="$VM_JOB_RUNNER_SOURCE_COMMIT" \
DESKTOP_AUTOMATION_SOURCE_FINGERPRINT="$VM_JOB_RUNNER_SOURCE_FINGERPRINT" \
DESKTOP_AUTOMATION_ARTIFACTS_DIR="$VM_JOB_RUNNER_ARTIFACTS_DIR" \
mise exec -- cargo run --locked -p window-management-macos --example owned_window_list
```

The [Desktop Actions readiness probe](../crates/desktop-actions-macos/examples/system_events_readiness_acceptance.rs)
requires a naturally cold graphical session in an owned non-root virtual Mac.
Supply the lease identifier from the owner, the private lease marker and
source selection file in that lease workspace. The private temporary workspace
directory name ends with the lease identifier. For the Kiseki VM Runner layout,
the marker is beside the captured source directory. Pass the owner-provided
lease to the guest command as its own input (`$lease` in this example).

```sh
mise exec -- cargo build --locked -p desktop-actions-macos --example system_events_readiness_acceptance
target/debug/examples/system_events_readiness_acceptance \
  --owned-lease "$lease" \
  --lease-marker "$(dirname "$(dirname "$VM_JOB_RUNNER_SOURCE_FILES")")/lease.json" \
  --source-selection "$VM_JOB_RUNNER_SOURCE_FILES"
```

Retain the source snapshot and guest verification receipt alongside the probe
output. Require `DESKTOP_ACTIONS_NATIVE_SYSTEM_EVENTS_COLD_START_CHECKED` for
cold-start evidence. The probe skips when System Events is already running
or the session has no foreground application.

## Windows acceptance

Use native 64-bit PowerShell, the pinned native Rust toolchain and Visual Studio
developer tools for the x64 target (`VsDevCmd.bat -host_arch=x64 -arch=x64`,
or `-host_arch=arm64 -arch=x64` on ARM64). Run from a clean committed checkout.

```powershell
pwsh -NoProfile -File scripts/check-windows.ps1
```

The gate checks root workspace tests and Clippy, builds native x64 fixtures in a
fresh isolated target directory, runs the independent consumers and verifies
the owned application lifecycle. It records source input hashes and executable
identities in a per-attempt evidence directory. Add `-Distribution` for package
checks. Use `-Plan actions`, `-Plan applications` or `-Plan window-management`
for a focused acceptance run.

Run live input and window effects only on an owned, isolated graphical desktop.

```powershell
pwsh -NoProfile -File scripts/check-windows.ps1 -OwnedDesktop -Plan actions
pwsh -NoProfile -File scripts/check-windows.ps1 -OwnedDesktop -Plan window-management
```

For a captured source without Git metadata, pass the owner-verified commit and
fingerprint, plus an absolute artifact directory. Kiseki VM Runner metadata can be
mapped at invocation:

```powershell
pwsh -NoProfile -File scripts/check-windows.ps1 -OwnedDesktop `
  -SourceCommit $env:VM_JOB_RUNNER_SOURCE_COMMIT `
  -SourceFingerprint $env:VM_JOB_RUNNER_SOURCE_FINGERPRINT `
  -ArtifactsDirectory $env:VM_JOB_RUNNER_ARTIFACTS_DIR
```

The supplied capture identity is recorded separately from the selected source
inputs hashed before and after the run. The actions fixture's private Cargo
workspace and Git-pinned capture dependency are separate from the SDK package
graph. Add `-CaptureDesktop` only when the isolated desktop owner approves
screen capture and has supplied a private artifact directory. The gate verifies
the fixture's capture result in that mode.

## Window selection benchmark

The [selection benchmark](../crates/window-management/examples/selection_benchmark.rs)
measures display selection for synthetic window and display geometry. Record
the source revision, machine and toolchain with the timings.

```sh
mise exec -- cargo run -p window-management --example selection_benchmark --release --locked --offline
```

## Distribution validation

`mise run check-package` builds all nine Cargo package archives and verifies
that their published manifests and sources compile. `mise run check-distribution`
runs the independent Cargo consumer workspace and verifies registry notices.
`mise run check-notices` pins
[Cargo License Notices](https://crates.io/crates/cargo-license-notices)
in [mise.toml](../mise.toml). It supplies the SDK-owned
[registry supplement catalog](../legal/registry-supplements/catalog.json) and
original license texts to the notice checker with
`--supplements legal/registry-supplements`. Every catalog entry must match a
package identity and archive checksum in `Cargo.lock`. When changing dependencies,
review the affected entries and preserve the original license bytes and provenance.

Before the first registry release, run `mise run check-package` on macOS and
Windows x64, `mise run check-distribution` on macOS, and
`mise run check-consumers` on Windows, plus the source checks and relevant
native acceptance checks. All nine packages share the workspace version. Cargo resolves
inter-package dependencies from the declared versions in release archives.
The packages can be published in dependency order with `cargo publish --workspace --locked
--exclude desktop-applications-macos-acceptance --exclude desktop-applications-windows-acceptance`
from the release checkout, after the registry names and release authorization
are confirmed. Portable crates precede the platform adapters; Desktop Actions
adapters also depend on the corresponding Desktop Applications and Window
Management crates. Switch downstream Git pins to registry versions once the
required versions are available.

The [distribution workflow](../.github/workflows/check-distribution.yml) runs
package archive verification and the independent Cargo consumers on macOS 27
and Windows x64. It verifies macOS registry notices and builds the Windows
acceptance fixtures. Once the selected commit is on GitHub's `main`, dispatch
it in this SDK repository.

```sh
gh workflow run check-distribution.yml -R naviapps/desktop-automation --ref main
```

Run the [owned Windows acceptance](#windows-acceptance) separately for
isolated native effects, committed Git consumer checks and receipts.
