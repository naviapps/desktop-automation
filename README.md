# Desktop Automation

Rust SDKs for desktop actions, application discovery and lifecycle, and window
management on macOS and Windows. Each SDK has a shared crate for portable values
and policy, plus platform adapters for native queries and effects.

| Guide                                                 | Choose it to                                                                            | Shared crate           |
| ----------------------------------------------------- | --------------------------------------------------------------------------------------- | ---------------------- |
| [Desktop Actions](docs/actions/README.md)             | Discover and validate actions, save requests, and execute them on a desktop             | `desktop-actions`      |
| [Desktop Applications](docs/applications/README.md)   | Identify, observe, open and control applications, or read their display names and icons | `desktop-applications` |
| [Window Management](docs/window-management/README.md) | Find windows and displays, calculate placement, and control native windows              | `window-management`    |

## Installation

Use Rust 1.99 or later and a linker for your target. Add the libraries as Cargo
Git dependencies. Use the same full
[published Git revision](https://github.com/naviapps/desktop-automation/commits/main/)
for every Desktop Automation crate in your application so shared types come
from the same Cargo source. Read the SDK guides at the revision you pin.

To verify a first installation, create a portable Desktop Actions example
from a directory outside the SDK checkout and any existing Cargo workspace.

```sh
cargo new --edition 2024 automation-example
cd automation-example
```

Add the dependency under `[dependencies]` in `Cargo.toml` and replace
`<full-commit-sha>` with the published revision you chose.

```toml
desktop-actions = { git = "https://github.com/naviapps/desktop-automation.git", rev = "<full-commit-sha>" }
```

Copy the Rust example from
[Discover and plan actions](docs/actions/README.md#discover-and-plan-actions)
into `src/main.rs` and run `cargo run`. It prints the catalog and a URL action
plan for each platform. Planning runs with ordinary user permissions.

For native operations, add the `-macos` or `-windows` package under the
corresponding Cargo target section, as shown in each guide. The macOS adapters
use the Xcode command-line tools. The Windows guides use a Windows 11 desktop
and the Rust MSVC toolchain.

Run `cargo doc -p desktop-actions --open` to browse the example's SDK API
documentation. The guides link to the shared and native entry points for
capabilities, inputs, and platform-specific behavior.

## Contributing

See [Development and validation](docs/DEVELOPMENT.md) for source checks,
standalone Git consumer checks, native acceptance and distribution validation.

## License

[MIT](LICENSE). Keep the included notices with redistributed artifacts.
[Third-party notices](ThirdParty/) include the original
[App Runtime Kit license](ThirdParty/app-runtime-kit/LICENSE) and the
[registry notice manifest](ThirdParty/registry-upstream-notices.json) that
records the retained license texts, package archives and source revisions.
The selected objc2 packages are used under their
[MIT terms](ThirdParty/RegistryUpstream/objc2-upstream/LICENSE-MIT.txt).
