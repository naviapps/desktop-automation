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

`mise run check` runs Rust formatting, Clippy, tests, unused dependency checks
and GitHub Actions workflow lint. The [source workflow](../.github/workflows/check.yml)
checks Markdown and runs Rust checks on macOS 26, macOS 27 and Windows x64.

For a smaller local pass, use `mise run check-source` for Rust or
`mise run check-quality` for dependencies and workflows.
Use `mise run clean` to remove Cargo artifacts from `target`.
[SDK Tooling configuration](../sdk-tooling.toml) pins the CLI and declares the
verification plans. Use `mise tasks ls` to list the tasks and
`mise run sdk-tooling -- --help` for the [SDK Tooling CLI](https://github.com/naviapps/rust-sdk-tooling).

## Installed Rust consumers

Run from a clean, committed checkout. Each consumer uses an independent Git
mirror of the selected commit and its own Cargo lockfile. A fresh Cargo cache
can fetch the public registry dependencies.

```sh
mise run rust-consumer -- --plan actions
mise run rust-consumer -- --plan applications
mise run rust-consumer -- --plan window-management
```

For a shallow checkout, pass a complete repository or bundle as
`--git-source <path>`. Pass `--evidence <path>` with an unused path outside the
checkout to retain results.

| Plan                | Consumer                                                                      | Coverage                                                                    |
| ------------------- | ----------------------------------------------------------------------------- | --------------------------------------------------------------------------- |
| `actions`           | [Desktop Actions](../fixtures/consumers/rust/actions/src/main.rs)             | Portable plans and saved actions, typed native outcomes, macOS hotkey linkage |
| `applications`      | [Desktop Applications](../fixtures/consumers/rust/applications/src/main.rs)   | Shared-only identity, stale targets and resource cache, plus native queries and picker labels |
| `window-management` | [Window Management](../fixtures/consumers/rust/window-management/src/main.rs) | Shared-only geometry and display selection, plus native adapter queries     |

The macOS `actions` consumer links hotkey registration and cleanup and looks
up a key's display text. Exercise live registration and event delivery in an
owned graphical session.

## macOS acceptance

Run native effects in an owned, isolated graphical guest. The
[Desktop Applications fixture guide](../fixtures/acceptance/applications/macos/README.md)
covers lifecycle, resources and cancellation of AppKit opening requests.

The [Window Management fixture](../crates/window-management-macos/examples/owned_window_list.rs)
checks window ordering, transparent overlap and fresh reads after closure.
Set `VM_JOB_RUNNER_OWNED_VM=1` in the owned profile and use the source commit and
fingerprint supplied by VM Job Runner.

```sh
WINDOW_MANAGEMENT_RUN_OWNED_CG_TESTS=1 mise exec -- cargo run --locked \
  -p window-management-macos --example owned_window_list
```

The [Desktop Actions readiness probe](../crates/desktop-actions-macos/examples/system_events_readiness_acceptance.rs)
requires a naturally cold graphical session. Use a
[VM Job Runner source snapshot](https://github.com/naviapps/vm-job-runner/blob/main/docs/LOCAL-VERIFICATION.md)
and pass the lease as `NAVI_DESKTOP_ACTIONS_OWNED_SYSTEM_EVENTS`.

```sh
mise exec -- cargo build --locked -p desktop-actions-macos --example system_events_readiness_acceptance
target/debug/examples/system_events_readiness_acceptance
```

Require `DESKTOP_ACTIONS_NATIVE_SYSTEM_EVENTS_COLD_START_CHECKED` for cold-start
evidence. The probe skips when System Events is already running or the session
has no foreground application.

## Windows acceptance

Review and trust `mise.toml`. Install the pinned host Rust toolchain, MSVC and
the `x86_64-pc-windows-msvc` Rust target and libraries. See the
[Windows on Arm setup](https://github.com/naviapps/rust-sdk-tooling#windows-on-arm)
for Arm64 hosts using x64 emulation. Use a clean Git checkout of the selected
commit inside the owned worker for the complete gate.

```powershell
mise run --skip-tools windows-acceptance -- --plan actions
mise run --skip-tools rust-consumer -- --plan actions --windows-architecture x64
mise run --skip-tools windows-acceptance -- --plan applications
mise run --skip-tools windows-acceptance -- --plan window-management
```

The `applications` plan launches an owned Win32 process for lifecycle checks.
When VM Job Runner provides a source commit and fingerprint, its
`--workspace-only` option runs the workspace checks and lifecycle fixture
separately from the installed consumer.

The `actions` and `window-management` plans build their fixtures by default.
In an owned, isolated graphical worker, add `--desktop` to exercise native effects.

```powershell
mise run --skip-tools windows-acceptance -- --plan actions --desktop
mise run --skip-tools windows-acceptance -- --plan window-management --desktop
```

The [actions controller](../fixtures/acceptance/actions/windows/host/src/controller.rs)
exercises input, shell and capture behavior with controlled targets.
The [window controller](../fixtures/acceptance/window-management/windows/controller/main.rs)
exercises window geometry, state, point selection and close requests.
The separate `rust-consumer` command runs the installed Desktop Actions client.
The `applications` and `window-management` plans include their installed Git
consumers.

SDK Tooling writes receipts under `RUNNER_TEMP/sdk-acceptance` when
`RUNNER_TEMP` is supplied, otherwise under `VM_JOB_RUNNER_ARTIFACTS_DIR` when set,
or `.native-build`. The actions receipt records the capture dependency pin
under `gitSources` and includes the live report under `desktopFixture` for an
owned desktop run. For owned VM capture validation, use
`VM_JOB_RUNNER_OWNED_VM=1` with a private artifact directory and require the
`window and desktop capture preserved the owned target's opaque RGBA color bands`
step in the desktop report.

## Window selection benchmark

The [selection benchmark](../crates/window-management/examples/selection_benchmark.rs)
measures display selection for synthetic window and display geometry. Record
the source revision, machine and toolchain with the timings.

```sh
mise exec -- cargo run -p window-management --example selection_benchmark --release --locked --offline
```

## Distribution validation

Run `mise run check-distribution` on macOS from a clean, committed checkout to
verify installed clients and macOS registry notices. Once the selected commit
is on GitHub's `main`, maintainers can dispatch the hosted macOS and Windows
plans.

```sh
gh workflow run check-sdk-distribution.yml -R naviapps/rust-sdk-tooling \
  -f sdk=desktop-automation -f "revision=$(git rev-parse HEAD)"
```

The hosted Windows plan checks all three installed clients, retains acceptance
receipts, runs application and window-management fixtures and builds the
Desktop Actions fixture. Desktop Actions desktop effects use the separate
[owned Windows run](#windows-acceptance).
