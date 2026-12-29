# Owned macOS application acceptance

Run OS acceptance only in an owned, isolated macOS GUI guest. Verify macOS 26
separately from newer runtimes. The [Rust Host](src/bin/host/main.rs) stages and
signs a windowed Target app with a unique bundle identifier in a private temporary
directory. Both executables use the workspace's locked Rust dependencies and the
AppKit SDK.

Prepare the pinned toolchain and fetch the locked Cargo dependencies using
[development and validation](../../../../docs/DEVELOPMENT.md).
Run these checks from the SDK root to test the opening request and compile the
fixture without launching apps.

```sh
mise exec -- cargo test -p desktop-applications-macos --locked --offline opening_request
MACOSX_DEPLOYMENT_TARGET=26.0 mise exec -- cargo build \
  -p desktop-applications-macos-acceptance --bins --locked --offline --target-dir target
```

After building in the owned guest, run the Host alongside the Target executable.
Omit the case variable to include lifecycle acceptance.

```sh
DESKTOP_APPLICATIONS_ACCEPTANCE_CASE=opening-cancellation \
  target/debug/desktop-applications-macos-host
```

## Opening cancellation

The Host installs the result callback and commits dispatch through the Rust
opening request. It then cancels at the dispatch boundary and hands the request
to live AppKit. Cancellation must win within two seconds, and the subsequent
AppKit callback must not produce a second result. The Host resolves the next
launch by name from the fixture directory. It must complete from its own AppKit
callback, and both receipts must identify distinct owned processes.

Success prints `Native macOS cancellation before a real late AppKit callback and
independent next launch passed.` Cleanup waits for dispatched callbacks, then
terminates only processes matching both the unique identifier and staged path.
Each Target exits if the Host dies or its bounded lifetime expires. The Host
removes its staged app and temporary work root after the run.

## Lifecycle acceptance

The default run opens the Target by URL in accepting mode and by registered
identifier in refusing mode. The refusing case supplies the owned bundle through
a fixture workspace registration lookup. The Host dispatches both configurations
through live AppKit, observes launch and termination, and rejects a stale process
creation token. The termination-only observer is dropped before the next launch,
while the full observer continues to receive events. The Host checks an accepted
hide request against the resulting AppKit state, or compares rejection against a
direct AppKit request for the same owned process. It requests activation and
revalidates the process off the main thread before and after termination. It
verifies graceful termination, refusal and forced termination.

The running-application observer must stay quiet before policy changes. The
Target acknowledges switching from regular to accessory and back to regular.
For each transition, the Host verifies a fresh SDK invalidation, the expected
AppKit activation policy for the same PID, and the corresponding regular label
removal or return. An independent AppKit membership observer detects any
workspace membership change during this probe.

After the Target exits, the Host reads its installed `CFBundleDisplayName` and
native icon through the same fixture registration lookup. After dropping the
resource owner, it renders the AppKit image returned for the owned bundle path.
An injected workspace and its private notification center exercise scoped cache
invalidation, observer removal, and resource ownership.

## Run with Kiseki VM Runner

Use [Kiseki VM Runner local verification](https://github.com/naviapps/kiseki-vm-runner/blob/main/docs/LOCAL-VERIFICATION.md)
with an owned Tart profile, a logged-in GUI user, Xcode developer tools,
and an available execution lease. Build for the guest architecture on the host,
then transfer the two binaries and their source and hash records to the offline
guest. The example targets an arm64 guest and runs the full acceptance.

Set `sdk` to the absolute path of a clean SDK checkout at the revision under test,
and `fixture_archive` to an absolute output path outside the checkout.

```sh
set -e
cd "$sdk"
stage=$(/usr/bin/mktemp -d)
trap '/bin/rm -rf "$stage"' EXIT
vm-job-runner snapshot-workspace "$sdk" > "$stage/source-snapshot.json"
test "$(/usr/bin/plutil -extract dirty raw -expect bool -o - "$stage/source-snapshot.json")" = false
snapshot_sha256=$(/usr/bin/plutil -extract snapshotSha256 raw -expect string -o - "$stage/source-snapshot.json")
MACOSX_DEPLOYMENT_TARGET=26.0 mise exec -- cargo build \
  -p desktop-applications-macos-acceptance --bins --locked --offline \
  --target aarch64-apple-darwin --target-dir "$stage/build"
vm-job-runner snapshot-workspace "$sdk" > "$stage/after-build.json"
/usr/bin/cmp "$stage/source-snapshot.json" "$stage/after-build.json"
for binary in desktop-applications-macos-host desktop-applications-macos-target; do
  /bin/cp "$stage/build/aarch64-apple-darwin/debug/$binary" "$stage/"
done
(
  cd "$stage"
  /usr/bin/shasum -a 256 desktop-applications-macos-host \
    desktop-applications-macos-target source-snapshot.json > SHA256SUMS
  COPYFILE_DISABLE=1 /usr/bin/tar -cf "$fixture_archive" \
    desktop-applications-macos-host desktop-applications-macos-target source-snapshot.json SHA256SUMS
)
fixture_sha256=$(/usr/bin/shasum -a 256 "$fixture_archive" | /usr/bin/cut -d ' ' -f 1)
```

Set `config` to the reviewed Kiseki VM Runner configuration and `results` to a
directory outside the SDK and controller state. Kiseki VM Runner verifies the
source snapshot before acquiring the lease and records the archive hash as
command input. In the guest, the command checks both binaries and compares
their captured source to Kiseki VM Runner's source identity.

```sh
vm-job-runner --config "$config" verify-workspace macos-26 \
  --workspace "$sdk" --results "$results" \
  --expect-snapshot-sha256 "$snapshot_sha256" \
  --guest-offline --guest-stdin "$fixture_archive" \
  -- /bin/sh -ec '
    stage=$(/usr/bin/mktemp -d)
    trap '\''/bin/rm -rf "$stage"'\'' EXIT
    /bin/cat > "$stage/fixture.tar"
    printf "%s  %s\n" "$1" "$stage/fixture.tar" | /usr/bin/shasum -a 256 -c -
    /usr/bin/tar -xf "$stage/fixture.tar" -C "$stage"
    (cd "$stage" && /usr/bin/shasum -a 256 -c SHA256SUMS)
    source="$stage/source-snapshot.json"
    test "$(/usr/bin/plutil -extract snapshotSha256 raw -expect string -o - "$source")" = "$2"
    test "$(/usr/bin/plutil -extract dirty raw -expect bool -o - "$source")" = false
    test "$(/usr/bin/plutil -extract commit raw -expect string -o - "$source")" = "$VM_JOB_RUNNER_SOURCE_COMMIT"
    test "$(/usr/bin/plutil -extract contentSha256 raw -expect string -o - "$source")" = "$VM_JOB_RUNNER_SOURCE_FINGERPRINT"
    /bin/cp "$stage/source-snapshot.json" "$stage/SHA256SUMS" "$VM_JOB_RUNNER_ARTIFACTS_DIR/"
    /usr/bin/sw_vers -productVersion
    "$stage/desktop-applications-macos-host"
  ' sdk-acceptance "$fixture_sha256" "$snapshot_sha256"
```

Keep `lease.json`, `vm.log`, `source-snapshot.json` and `SHA256SUMS` as evidence
of source inputs, native results and cleanup. Use `--target x86_64-apple-darwin`
and the matching build directory for an x86_64 guest.
