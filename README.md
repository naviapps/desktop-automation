# Desktop Automation

Rust crates for automating the desktop on macOS and Windows.

| Crate                                               | Use it to                                                     |
| --------------------------------------------------- | ------------------------------------------------------------- |
| [desktop-actions](crates/desktop-actions)           | Validate, save and run actions such as shortcuts and launches |
| [desktop-applications](crates/desktop-applications) | Find, observe, open and control applications                  |
| [window-management](crates/window-management)       | Find, place and move windows                                  |

Each crate works on its own. The data types and planning functions run on any platform and need no
desktop. The `native` feature adds the `macos` and `windows` modules, which do the work.

The crates never ask for a permission. On macOS, controlling windows and sending keys need the
Accessibility permission, which your application requests. The
[system-permissions](https://github.com/naviapps/system-permissions) crate can help.

## Development

Before opening a pull request, run `mise run check` with [mise](https://mise.jdx.dev/). The tests use
no permission and leave the desktop alone. Programs that do control a real desktop are in
[acceptance](acceptance), for use in a virtual machine.

For a release, update the version in `Cargo.toml` and `Cargo.lock`. Commit to `main` and push a
matching tag such as `v0.2.0`. The Release workflow runs the checks, publishes the crates to crates.io
with Trusted Publishing and creates the GitHub release. Run it manually to check authentication only.

## License

[MIT](LICENSE)
