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

check_portable() {
  check_graph desktop-actions host-tuple 'desktop-actions window-management'
  check_graph desktop-applications host-tuple desktop-applications
  check_graph window-management host-tuple window-management
}

check_macos() {
  check_graph desktop-actions aarch64-apple-darwin 'desktop-actions desktop-actions-macos desktop-applications desktop-applications-macos window-management window-management-macos objc2' --features macos
  check_graph desktop-applications aarch64-apple-darwin 'desktop-applications desktop-applications-macos objc2' --features macos
  check_graph window-management aarch64-apple-darwin 'window-management window-management-macos objc2' --features macos
}

check_windows() {
  check_graph desktop-actions x86_64-pc-windows-msvc 'desktop-actions desktop-actions-windows desktop-applications desktop-applications-windows window-management window-management-windows windows-sys' --features windows
  check_graph desktop-applications x86_64-pc-windows-msvc 'desktop-applications desktop-applications-windows windows-sys' --features windows
  check_graph window-management x86_64-pc-windows-msvc 'window-management window-management-windows windows-sys' --features windows
}

case "${1:-all}" in
  portable) check_portable ;;
  macos) check_macos ;;
  windows) check_windows ;;
  all)
    check_portable
    check_macos
    check_windows
    ;;
  *)
    printf 'Usage: %s [portable|macos|windows|all]\n' "$0" >&2
    exit 2
    ;;
esac
