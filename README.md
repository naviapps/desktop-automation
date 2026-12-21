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

To try any SDK independently, create a directory outside the
SDK checkout and any existing Cargo workspace.

```sh
mkdir automation-example
cd automation-example
```

With rustup, save a `rust-toolchain.toml` with the Rust release [pinned by the
SDK revision](rust-toolchain.toml) before initializing the project.

```toml
[toolchain]
channel = "1.100.1"
profile = "minimal"
```

Put rustup's Cargo bin directory first on `PATH` for the current shell.
On macOS or Linux, run the following commands.

```sh
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
cargo init --edition 2024
```

On Windows, use the Rust MSVC toolchain and install its
[C++ build tools and Windows SDK prerequisites](https://rust-lang.github.io/rustup/installation/windows-msvc.html).
In PowerShell, run these commands from the example directory.

```powershell
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$env:Path = "$(Join-Path $cargoHome 'bin');$env:Path"
cargo init --edition 2024
```

Follow the installation section of the SDK guide above to add its shared
dependency and run its portable example. Replace `<FULL_PUBLISHED_COMMIT_SHA>`
with your chosen revision. When you need native operations, add the adapter
under the target section shown in the guide. The macOS adapters use the Xcode
command-line tools. The Windows guides use a Windows 11 desktop.

Run `cargo doc -p PACKAGE --open` with the package name to browse its API
documentation.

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
