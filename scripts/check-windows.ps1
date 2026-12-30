#Requires -Version 7.4
param(
    [ValidateSet('all', 'actions', 'applications', 'window-management')]
    [string]$Plan = 'all',
    [switch]$Distribution,
    [switch]$OwnedDesktop,
    [switch]$CaptureDesktop,
    [string]$SourceCommit,
    [string]$SourceFingerprint,
    [string]$ArtifactsDirectory
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-StrictMode -Version Latest

$captured = [bool]($SourceCommit -or $SourceFingerprint)
if ($captured -and ($Distribution -or $env:GITHUB_ACTIONS -eq 'true' -or
        $SourceCommit -cnotmatch '^[a-f0-9]{40}$' -or $SourceFingerprint -cnotmatch '^[a-f0-9]{64}$')) {
    throw 'Captured source requires an owner-verified full commit and SHA-256 on an owned worker.'
}
if ($OwnedDesktop -and $env:GITHUB_ACTIONS -eq 'true') {
    throw 'Native desktop fixtures require an owned, isolated desktop.'
}
if ($CaptureDesktop -and (-not $OwnedDesktop -or $Plan -notin 'all', 'actions' -or
        -not $ArtifactsDirectory -or -not (Test-Path -LiteralPath $ArtifactsDirectory -PathType Container))) {
    throw 'Desktop capture requires explicit ownership and an existing private artifact directory.'
}
if ($Distribution -and $Plan -ne 'all') {
    throw 'Distribution checks cover all SDK packages and consumers.'
}

$architecture = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture
if (-not $IsWindows -or $architecture -notin 'X64', 'Arm64' -or
    $architecture -ne [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture) {
    throw 'Run native 64-bit PowerShell on Windows x64 or ARM64.'
}
$hostArch = $architecture.ToString().ToLowerInvariant()
if ($env:VSCMD_ARG_HOST_ARCH -ne $hostArch -or $env:VSCMD_ARG_TGT_ARCH -ne 'x64' -or -not $env:VCToolsInstallDir) {
    throw "Initialize Visual Studio with -host_arch=$hostArch -arch=x64."
}

function Assert-OrdinaryPath([string]$Path, [switch]$Directory, [switch]$AllowMissing) {
    $full = [IO.Path]::GetFullPath($Path)
    for ($current = $full; $current; $current = [IO.Path]::GetDirectoryName($current)) {
        if ($AllowMissing -and -not (Test-Path -LiteralPath $current)) { continue }
        $item = Get-Item -LiteralPath $current -Force
        if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            $item.PSIsContainer -ne ($Directory.IsPresent -or $current -ne $full)) {
            throw "Expected an ordinary source or evidence path: $current"
        }
    }
}

function Get-TreeFiles([string]$Directory) {
    Assert-OrdinaryPath $Directory -Directory
    foreach ($item in Get-ChildItem -LiteralPath $Directory -Force) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Unexpected source reparse point: $($item.FullName)"
        }
        if ($item.PSIsContainer) {
            if ($item.Name -ne 'target') { Get-TreeFiles $item.FullName }
        } else { $item.FullName }
    }
}

function Get-SourceInputs([string]$Directory) {
    $names = [System.Collections.Generic.List[string]]::new()
    foreach ($name in @('Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'README.md', 'LICENSE')) {
        $names.Add($name)
    }
    foreach ($tree in @('crates', 'fixtures', 'scripts', 'legal')) {
        foreach ($file in Get-TreeFiles (Join-Path $Directory $tree)) {
            $names.Add([IO.Path]::GetRelativePath($Directory, $file).Replace('\', '/'))
        }
    }
    if (Test-Path -LiteralPath (Join-Path $Directory '.cargo')) {
        foreach ($file in Get-TreeFiles (Join-Path $Directory '.cargo')) {
            $names.Add([IO.Path]::GetRelativePath($Directory, $file).Replace('\', '/'))
        }
    }
    $names.Sort([StringComparer]::Ordinal)
    $inputs = [ordered]@{}
    foreach ($name in $names) {
        if ($name -cnotmatch '^[A-Za-z0-9._/-]+$' -or $name -match '(^|/)\.\.?(/|$)') {
            throw "Invalid source path: $name"
        }
        $file = Join-Path $Directory $name
        Assert-OrdinaryPath $file
        $inputs[$name] = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    return $inputs
}

function Get-InputFingerprint($Inputs) {
    $bytes = [Text.Encoding]::UTF8.GetBytes(($Inputs | ConvertTo-Json -Compress))
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
}

function Get-CleanRevision($Inputs) {
    foreach ($name in @('GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE', 'GIT_COMMON_DIR', 'GIT_OBJECT_DIRECTORY', 'GIT_ALTERNATE_OBJECT_DIRECTORIES')) {
        if ([Environment]::GetEnvironmentVariable($name)) { throw "Unexpected Git override: $name" }
    }
    $checkout = git rev-parse --show-toplevel
    if ([IO.Path]::GetFullPath($checkout) -ne $root) { throw 'Run against the SDK checkout root.' }
    $revision = git rev-parse --verify 'HEAD^{commit}'
    if ($revision -cnotmatch '^[a-f0-9]{40}$' -or ($env:GITHUB_SHA -and $env:GITHUB_SHA -cne $revision)) {
        throw 'Source differs from the expected Git revision.'
    }
    if (git -c core.fsmonitor=false -c core.untrackedCache=false status --porcelain=v1 --untracked-files=all) {
        throw 'Use a clean committed SDK checkout.'
    }
    git diff --cached --no-ext-diff --quiet HEAD --
    $paths = [System.Collections.Generic.List[string]]::new()
    $blobs = [System.Collections.Generic.List[string]]::new()
    foreach ($entry in git -c core.quotePath=false ls-files -v --stage) {
        if ($entry -cnotmatch '^H 100(?:644|755) ([a-f0-9]{40}) 0\t([A-Za-z0-9._/-]+)$') {
            throw 'Use ordinary tracked files without hidden index flags or submodules.'
        }
        $blobs.Add($Matches[1])
        $paths.Add($Matches[2])
        Assert-OrdinaryPath (Join-Path $root $Matches[2])
    }
    # Check bytes as well as status; Git can trust stale file metadata.
    $actual = @($paths | git hash-object --no-filters --stdin-paths)
    if (($actual -join "`n") -cne ($blobs -join "`n")) {
        throw 'Source bytes differ from the Git index.'
    }
    foreach ($name in $Inputs.Keys) {
        if (-not $paths.Contains($name)) { throw "Source input is untracked: $name" }
    }
    return $revision
}

function Invoke-Cargo {
    rustup run $toolchain cargo @args
}

function Assert-X64Executable([string]$Path) {
    Assert-OrdinaryPath $Path
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw "Invalid DOS header: $Path" }
        $reader.BaseStream.Position = 0x3c
        $offset = $reader.ReadUInt32()
        if ($offset -lt 64) { throw "Invalid PE header offset: $Path" }
        $reader.BaseStream.Position = $offset
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw "Expected an x64 PE executable: $Path"
        }
    } finally { $reader.Dispose() }
}

$root = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
Assert-OrdinaryPath $root -Directory
if (-not $ArtifactsDirectory) {
    $ArtifactsDirectory = if ($env:RUNNER_TEMP) { Join-Path $env:RUNNER_TEMP 'sdk-acceptance' } else { Join-Path $root '.native-build' }
}
if (-not [IO.Path]::IsPathFullyQualified($ArtifactsDirectory)) { throw 'Use an absolute artifact directory.' }
$artifactBase = [IO.Path]::GetFullPath($ArtifactsDirectory)
$rootPrefix = $root.TrimEnd('\', '/') + '\'
$ignoredArtifacts = Join-Path $root '.native-build'
if (($artifactBase -eq $root -or $artifactBase.StartsWith($rootPrefix, [StringComparison]::OrdinalIgnoreCase)) -and
    $artifactBase -ne $ignoredArtifacts -and -not $artifactBase.StartsWith($ignoredArtifacts + '\', [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Use an artifact directory outside the SDK source or inside its ignored .native-build directory.'
}
Assert-OrdinaryPath $artifactBase -Directory -AllowMissing
$temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
Assert-OrdinaryPath $temp -Directory
$runName = "desktop-automation-windows-$([Guid]::NewGuid().ToString('N'))"
$work = Join-Path $temp $runName
$output = Join-Path $artifactBase $runName
New-Item -ItemType Directory -Path $work | Out-Null
Push-Location $root
$env:GIT_NO_REPLACE_OBJECTS = '1'
$env:GIT_NO_LAZY_FETCH = '1'
try {
    $inputs = Get-SourceInputs $root
    $inputFingerprint = Get-InputFingerprint $inputs
    if ($captured) {
        if (Test-Path -LiteralPath (Join-Path $root '.git')) {
            throw 'Use clean Git mode for a checkout with Git metadata.'
        }
    } else {
        $SourceCommit = Get-CleanRevision $inputs
    }

    # Compile an isolated copy of the exact selected source bytes.
    $source = Join-Path $work 'source'
    foreach ($name in $inputs.Keys) {
        $destination = Join-Path $source $name
        New-Item -ItemType Directory -Path (Split-Path -Parent $destination) -Force | Out-Null
        Copy-Item -LiteralPath (Join-Path $root $name) -Destination $destination
    }
    if ((Get-InputFingerprint (Get-SourceInputs $source)) -cne $inputFingerprint) {
        throw 'Copied source inputs differ from the selected source.'
    }

    Set-Location $source
    $target = 'x86_64-pc-windows-msvc'
    $rustHost = if ($hostArch -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { $target }
    $rustPin = [regex]::Match((Get-Content -LiteralPath rust-toolchain.toml -Raw), '(?m)^channel = "([0-9]+\.[0-9]+\.[0-9]+)"\r?$').Groups[1].Value
    if (-not $rustPin) { throw 'Expected an exact Rust release.' }
    $toolchain = "$rustPin-$rustHost"
    $env:RUSTUP_AUTO_INSTALL = '0'
    $rustInfo = rustup run $toolchain rustc -vV
    if ($rustInfo -cnotcontains "release: $rustPin" -or $rustInfo -cnotcontains "host: $rustHost") {
        throw "Use the pinned native Rust toolchain: $toolchain"
    }
    $rustInfo

    $compiler = Join-Path $env:VCToolsInstallDir "bin\Host$hostArch\x64"
    foreach ($tool in @('cl.exe', 'link.exe')) {
        $expected = (Get-Item -LiteralPath (Join-Path $compiler $tool)).FullName
        if ((Get-Command $tool -CommandType Application).Source -ne $expected) {
            throw "Expected the native-hosted x64 MSVC $tool."
        }
    }
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = Join-Path $compiler 'link.exe'
    $env:CC_x86_64_pc_windows_msvc = Join-Path $compiler 'cl.exe'
    $env:RUSTC = rustup which --toolchain $toolchain rustc
    Remove-Item Env:RUSTC_WRAPPER, Env:RUSTC_WORKSPACE_WRAPPER, Env:RUSTFLAGS,
        Env:CARGO_ENCODED_RUSTFLAGS, Env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER,
        Env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS -ErrorAction SilentlyContinue
    $env:CARGO_TARGET_DIR = Join-Path $work 'target'
    $env:CARGO_INCREMENTAL = '0'
    rustup target add --toolchain $toolchain $target

    Write-Host "Source commit: $SourceCommit; selected inputs SHA-256: $inputFingerprint"
    if ($captured) { Write-Host "Owner-supplied source fingerprint: $SourceFingerprint" }
    # Distribution needs all locked dependencies for packaging and consumer graphs.
    $fetchTarget = @()
    if (-not $Distribution) { $fetchTarget = @('--target', $target) }
    Invoke-Cargo fetch --locked @fetchTarget
    Invoke-Cargo clippy --workspace --all-targets --locked --offline --target $target '--' -D warnings
    Invoke-Cargo test --workspace --locked --offline --target $target

    $plans = if ($Plan -eq 'all') { @('actions', 'applications', 'window-management') } else { @($Plan) }
    $fixturePaths = [ordered]@{}
    if ('actions' -in $plans) {
        # Resolve the capture dependency in a new cache so a modified cached Git
        # checkout cannot stand in for the pinned commit.
        $previousCargoHome = $env:CARGO_HOME
        try {
            $env:CARGO_HOME = Join-Path $work 'cargo-home'
            $manifest = 'fixtures/acceptance/actions/windows/Cargo.toml'
            Invoke-Cargo fetch --manifest-path $manifest --locked --target $target
            Invoke-Cargo clippy --manifest-path $manifest --profile windows-fixture --workspace --all-targets --locked --offline --target $target '--' -D warnings
            Invoke-Cargo test --manifest-path $manifest --profile windows-fixture --workspace --locked --offline --target $target
            Invoke-Cargo build --manifest-path $manifest --profile windows-fixture --workspace --locked --offline --target $target
        } finally { $env:CARGO_HOME = $previousCargoHome }
        $fixturePaths.actions = @('windows-fixture/desktop-actions-windows-acceptance-host.exe', 'windows-fixture/desktop-actions-windows-acceptance-target.exe')
    }
    if ('applications' -in $plans) {
        Invoke-Cargo build --package desktop-applications-windows-acceptance --bins --locked --offline --target $target
        $fixturePaths.applications = @('debug/desktop-applications-windows-host.exe', 'debug/desktop-applications-windows-target.exe')
    }
    if ('window-management' -in $plans) {
        Invoke-Cargo build --package window-management-windows --examples --locked --offline --target $target
        $fixturePaths['window-management'] = @('debug/examples/window-acceptance-controller.exe', 'debug/examples/window-acceptance-target.exe')
    }

    $consumer = 'fixtures/consumers/rust/Cargo.toml'
    Invoke-Cargo fetch --manifest-path $consumer --locked @fetchTarget
    foreach ($plan in $plans) {
        $package = if ($plan -eq 'window-management') { 'window-management-consumer' } else { "desktop-$plan-consumer" }
        Invoke-Cargo run --manifest-path $consumer --package $package --locked --offline --target $target
        Invoke-Cargo run --manifest-path $consumer --package $package --features windows --locked --offline --target $target
    }
    if ($Distribution) {
        Invoke-Cargo package --workspace --exclude desktop-applications-macos-acceptance --exclude desktop-applications-windows-acceptance --locked --offline --allow-dirty --target $target
    }

    New-Item -ItemType Directory -Path $output -Force | Out-Null
    Assert-OrdinaryPath $output -Directory
    Write-Host "Windows evidence: $output"
    $fixtures = [ordered]@{}
    $reports = [ordered]@{}
    $targetDir = Join-Path $env:CARGO_TARGET_DIR $target
    foreach ($plan in $plans) {
        $pair = @($fixturePaths[$plan] | ForEach-Object { Join-Path $targetDir $_ })
        foreach ($exe in $pair) {
            Assert-X64Executable $exe
            $fixtures[[IO.Path]::GetFileName($exe)] = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
        }
        if ($OwnedDesktop -or $plan -eq 'applications') {
            $reportDir = Join-Path $output $plan
            if ($plan -eq 'applications') {
                $log = Join-Path $output 'applications.log'
                & $pair[0] $pair[1] | Tee-Object -FilePath $log | Out-Host
                $reports[$plan] = [ordered]@{
                    status = 'passed'
                    sha256 = (Get-FileHash -LiteralPath $log -Algorithm SHA256).Hash.ToLowerInvariant()
                }
            } else {
                # Capture is deliberately a separate opt-in from native effects.
                $env:DESKTOP_AUTOMATION_OWNED_GUEST = if ($CaptureDesktop -and $plan -eq 'actions') { '1' } else { $null }
                $env:DESKTOP_AUTOMATION_ARTIFACTS_DIR = $artifactBase
                & $pair[0] $pair[1] $reportDir
                $report = Join-Path $reportDir 'result.json'
                Assert-OrdinaryPath $report
                $result = Get-Content -LiteralPath $report -Raw | ConvertFrom-Json -AsHashtable
                if ($result['status'] -cne 'passed') { throw "Native $plan fixture did not pass." }
                if ($CaptureDesktop -and $plan -eq 'actions' -and
                    $result['steps'] -cnotcontains "window and desktop capture preserved the owned target's opaque RGBA color bands") {
                    throw 'The Actions fixture did not verify desktop capture.'
                }
                $reports[$plan] = [ordered]@{
                    sha256 = (Get-FileHash -LiteralPath $report -Algorithm SHA256).Hash.ToLowerInvariant()
                    result = $result
                }
            }
        }
        foreach ($exe in $pair) {
            $expected = $fixtures[[IO.Path]::GetFileName($exe)]
            if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant() -cne $expected) {
                throw 'A built fixture changed during acceptance.'
            }
            $retained = Join-Path $output ([IO.Path]::GetFileName($exe))
            Copy-Item -LiteralPath $exe -Destination $retained
            if ((Get-FileHash -LiteralPath $retained -Algorithm SHA256).Hash.ToLowerInvariant() -cne $expected) {
                throw 'Retained fixture bytes differ from the linked executable.'
            }
        }
    }

    Set-Location $root
    $current = Get-SourceInputs $root
    if ((-not $captured -and (Get-CleanRevision $current) -cne $SourceCommit) -or
        (Get-InputFingerprint $current) -cne $inputFingerprint -or
        (Get-InputFingerprint (Get-SourceInputs $source)) -cne $inputFingerprint) {
        throw 'Selected source inputs changed during acceptance.'
    }

    $capturePin = [regex]::Match((Get-Content -LiteralPath (Join-Path $source 'fixtures/acceptance/actions/windows/Cargo.lock') -Raw),
        '(?m)^name = "sdk-windows-capture"\r?\nversion = "[^"]+"\r?\nsource = "git\+https://github\.com/naviapps/rust-sdk-tooling\.git\?rev=([a-f0-9]{40})#\1"\r?$').Groups[1].Value
    if ('actions' -in $plans -and -not $capturePin) { throw 'Expected the exact Windows capture dependency pin.' }
    [ordered]@{
        status = 'passed'
        sourceCommit = $SourceCommit
        suppliedSourceFingerprint = if ($captured) { $SourceFingerprint } else { $null }
        selectedInputsSha256 = $inputFingerprint
        sourceInputs = $inputs
        hostArchitecture = $hostArch
        target = $target
        rust = $rustInfo -join "`n"
        osVersion = [Environment]::OSVersion.VersionString
        plan = $Plan
        distribution = $Distribution.IsPresent
        ownedDesktop = $OwnedDesktop.IsPresent
        captureDesktop = $CaptureDesktop.IsPresent
        captureDependency = if ('actions' -in $plans) { $capturePin } else { $null }
        linkedFixtures = $fixtures
        desktopFixtures = $reports
        runId = $env:GITHUB_RUN_ID
        runAttempt = $env:GITHUB_RUN_ATTEMPT
    } | ConvertTo-Json -Depth 25 | Set-Content -LiteralPath (Join-Path $output 'windows-acceptance.json') -Encoding utf8
    Write-Host "Windows x64 acceptance passed. Evidence: $output"
} finally {
    Pop-Location
    Remove-Item -LiteralPath $work -Recurse -Force
}
