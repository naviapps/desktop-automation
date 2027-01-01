# Acceptance programs

These programs check the native modules against a real desktop. They launch applications, send input and
move windows, so run them only in a virtual machine that you own and that nobody is using. `mise run
check` compiles them but never runs them.

| Platform | Checks                                    | Run                                                                                                |
| -------- | ----------------------------------------- | -------------------------------------------------------------------------------------------------- |
| macOS    | Opening, events, control, names and icons | `cargo build -p desktop-applications-macos-acceptance`, then `desktop-applications-macos-host`     |
| macOS    | The window list                           | `cargo run -p window-management --features native --example macos_window_list_probe`               |
| macOS    | Starting System Events                    | `cargo run -p desktop-actions --features native --example macos_system_events_probe`               |
| Windows  | Starting, events and control              | `cargo build -p desktop-applications-windows-acceptance`, then `desktop-applications-windows-host` |
| Windows  | Keyboard, shell, window and capture       | `cargo build -p desktop-actions-windows-acceptance`, then `desktop-actions-windows-host`           |
| Windows  | Window control                            | `cargo build -p window-management --features native --examples`, then `windows_window_probe`       |

Each host starts the target next to it, which is a small application with windows of its own, and
removes it afterwards. The Windows programs need the `x86_64-pc-windows-msvc` target.

- `desktop-applications-macos-host` takes `DESKTOP_APPLICATIONS_ACCEPTANCE_CASE=opening-cancellation`
  to check only that a cancelled opening reports a single result.
- `desktop-actions-windows-host` takes the absolute paths of its target and of a new output directory.
  It captures the screen only with `DESKTOP_AUTOMATION_OWNED_GUEST=1` and an output directory inside
  `DESKTOP_AUTOMATION_ARTIFACTS_DIR`.
- `macos_window_list_probe` needs `DESKTOP_AUTOMATION_OWNED_GUEST=1`. Set
  `DESKTOP_AUTOMATION_SOURCE_COMMIT` and `DESKTOP_AUTOMATION_SOURCE_FINGERPRINT`, the SHA-256 of the
  source archive, to identify the tested code in its report.
- `macos_system_events_probe` needs a machine where System Events has not run yet. Pass `--owned-lease
  <UUID> --lease-marker <FILE> --source-selection <FILE>`, where the marker contains `{"lease":"<UUID>"}`.

Test macOS 15 and 26 as well as newer versions. Note the commit, the system version and the output of each run.
