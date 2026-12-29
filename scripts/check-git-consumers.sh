#!/bin/sh
set -eu

revision=${1:?Provide a full committed Desktop Automation revision}
case "$revision" in
  *[!0-9a-f]* | '') exit 2 ;;
esac
[ "${#revision}" -eq 40 ]
[ "$(git rev-parse --verify "$revision^{commit}")" = "$revision" ]

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
repository=https://github.com/naviapps/desktop-automation.git
for plan in actions applications window-management; do
  client="$work/$plan"
  mkdir "$client"
  git archive --format=tar "$revision:fixtures/consumers/rust/$plan" > "$work/client.tar"
  tar -xf "$work/client.tar" -C "$client"
  # Keep feature definitions and version requirements identical to the reviewed client.
  sed "s|path = \"../../../../crates/[^\"]*\"|git = \"$repository\", rev = \"$revision\"|g" "$client/Cargo.toml" > "$client/Cargo.toml.new"
  mv "$client/Cargo.toml.new" "$client/Cargo.toml"
  cargo generate-lockfile --manifest-path "$client/Cargo.toml"
  grep -F "source = \"git+$repository?rev=$revision#$revision\"" "$client/Cargo.lock" >/dev/null
  cargo run --locked --manifest-path "$client/Cargo.toml"
  cargo run --locked --manifest-path "$client/Cargo.toml" --features macos
  cargo run --locked --manifest-path "$client/Cargo.toml" --features windows
done
