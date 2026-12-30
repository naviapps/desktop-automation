#!/bin/sh
set -eu

manifest=fixtures/consumers/rust/Cargo.toml

check_graph() {
  package=$1
  target=$2
  expected=$3
  shift 3

  graph=$(cargo tree --manifest-path "$manifest" --package "$package-consumer" --target "$target" --locked --offline --edges normal --prefix none --format '{p}' "$@")
  actual=$(printf '%s\n' "$graph" | awk -v consumer="$package-consumer" '
    $1 != consumer && ($1 ~ /^(desktop-actions|desktop-applications|window-management)(-|$)/ ||
      $1 ~ /^(objc2|windows-sys|sdk-windows-capture)$/) { print $1 }
  ' | LC_ALL=C sort -u)
  expected=$(printf '%s\n' "$expected" | tr ' ' '\n' | LC_ALL=C sort)
  if [ "$actual" != "$expected" ]; then
    printf 'Unexpected %s consumer dependencies for %s:\n%s\nExpected:\n%s\n' "$package" "$target" "$actual" "$expected" >&2
    exit 1
  fi
}

check_native() {
  platform=$1
  target=$2
  binding=$3
  applications="desktop-applications desktop-applications-$platform"
  management="window-management window-management-$platform"
  check_graph desktop-actions "$target" "desktop-actions desktop-actions-$platform $applications $management $binding" --features "$platform"
  check_graph desktop-applications "$target" "$applications $binding" --features "$platform"
  check_graph window-management "$target" "$management $binding" --features "$platform"
}

mode=${1:-all}
case "$mode" in
  portable | macos | windows) set -- "$mode" ;;
  all | run) set -- portable macos windows ;;
  *)
    printf 'Usage: %s [portable|macos|windows|all|run]\n' "$0" >&2
    exit 2
    ;;
esac

for platform do
  case "$platform" in
    portable)
      check_graph desktop-actions host-tuple 'desktop-actions window-management'
      check_graph desktop-applications host-tuple desktop-applications
      check_graph window-management host-tuple window-management
      ;;
    macos) check_native macos aarch64-apple-darwin objc2 ;;
    windows) check_native windows x86_64-pc-windows-msvc windows-sys ;;
  esac
done

if [ "$mode" = run ]; then
  for package in desktop-actions desktop-applications window-management; do
    set -- --manifest-path "$manifest" --target-dir target --locked --offline --package "$package-consumer"
    cargo run "$@"
    cargo run "$@" --features macos
    cargo run "$@" --features windows
  done
fi
