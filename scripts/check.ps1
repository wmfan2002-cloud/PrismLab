#Requires -Version 7.0
<#
.SYNOPSIS
Run PrismLab's offline quality checks or the independent core coverage gate.
.EXAMPLE
pwsh -NoProfile -File ./scripts/check.ps1
.EXAMPLE
pwsh -NoProfile -File ./scripts/check.ps1 -Coverage
#>
[CmdletBinding()]
param(
    [switch]$Coverage
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$repositoryRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$coverageVersion = '0.6.21'
$corePackages = @('prismlab-domain', 'prismlab-runtime', 'prismlab-application', 'prismlab-host', 'prismlab-collaboration', 'prismlab-web')
# Per-crate ratchet floors: pure core crates stay at 80%; host/integration crates
# enforce a floor calibrated to offline testability without silently dropping below it.
$coreCoverageThresholds = @{
    'prismlab-domain'        = @{ Lines = 80; Functions = 80 }
    'prismlab-runtime'       = @{ Lines = 80; Functions = 80 }
    'prismlab-application'   = @{ Lines = 80; Functions = 80 }
    'prismlab-host'          = @{ Lines = 70; Functions = 70 }
    'prismlab-collaboration' = @{ Lines = 62; Functions = 63 }
    'prismlab-web'           = @{ Lines = 52; Functions = 48 }
}
$previousEnvironment = @{}
foreach ($name in @(
    'CARGO_NET_OFFLINE', 'CARGO_TARGET_DIR', 'RUSTDOCFLAGS', 'CARGO_LLVM_COV_SETUP',
    'CARGO_LLVM_COV_TARGET_DIR', 'CARGO_LLVM_COV_BUILD_DIR'
)) {
    $previousEnvironment[$name] = [Environment]::GetEnvironmentVariable($name)
}

function Invoke-CargoStep {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][string[]]$Arguments
    )

    Write-Host "`n==> $Name"
    Write-Host "cargo $($Arguments -join ' ')"
    & $script:cargoExecutable @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Name failed (exit code $LASTEXITCODE)."
    }
}

function Get-CoveragePathRegex {
    param([Parameter(Mandatory)][string]$Path)

    # LLVM can retain C:/prefix\suffix when Cargo's environment used forward
    # slashes. Match either separator at every boundary, not only the last one.
    $segments = [IO.Path]::GetFullPath($Path) -split '[\\/]'
    '^' + (($segments | ForEach-Object { [regex]::Escape($_) }) -join '[\\/]') + '([\\/]|$)'
}

Push-Location -LiteralPath $repositoryRoot
try {
    $script:cargoExecutable = (Get-Command cargo -CommandType Application -ErrorAction Stop).Source
    if (-not (Test-Path -LiteralPath 'Cargo.lock' -PathType Leaf)) {
        throw 'Cargo.lock is missing. Restore the tracked lockfile, or generate and review it explicitly when changing dependencies.'
    }

    # Offline also applies to the cargo metadata invocation used by rustfmt.
    $env:CARGO_NET_OFFLINE = 'true'
    $env:CARGO_LLVM_COV_SETUP = 'no'
    $env:RUSTDOCFLAGS = (@($previousEnvironment['RUSTDOCFLAGS'], '-D warnings') | Where-Object { $_ }) -join ' '

    if ($Coverage) {
        if (-not (Get-Command cargo-llvm-cov -CommandType Application -ErrorAction SilentlyContinue)) {
            throw "Coverage requires cargo-llvm-cov $coverageVersion and llvm-tools-preview. Prepare them explicitly: cargo install cargo-llvm-cov --version $coverageVersion --locked; rustup component add llvm-tools-preview."
        }
        $installedVersion = & $script:cargoExecutable llvm-cov --version
        if ($LASTEXITCODE -ne 0) {
            throw 'Could not read cargo-llvm-cov version.'
        }
        if ($installedVersion -notmatch "^cargo-llvm-cov $([regex]::Escape($coverageVersion))(\s|$)") {
            throw "Expected cargo-llvm-cov $coverageVersion; found '$installedVersion'. Use the documented pinned tool version."
        }

        $metadataJson = Invoke-CargoStep 'Read workspace packages' @(
            'metadata', '--format-version', '1', '--no-deps', '--locked', '--offline'
        )
        $metadata = ($metadataJson -join [Environment]::NewLine) | ConvertFrom-Json
        $workspacePackages = @($metadata.packages | Where-Object {
            $_.id -in $metadata.workspace_members
        })
        foreach ($package in $corePackages) {
            if ($package -notin $workspacePackages.name) {
                throw "Required core coverage package is missing from the workspace: $package"
            }
        }

        $targetRoot = [IO.Path]::GetFullPath((Join-Path $repositoryRoot 'target'))
        $coverageTarget = [IO.Path]::GetFullPath((Join-Path $targetRoot 'llvm-cov-target'))
        $coverageOutput = [IO.Path]::GetFullPath((Join-Path $targetRoot 'llvm-cov'))
        foreach ($path in @($targetRoot, $coverageTarget, $coverageOutput)) {
            if ((Test-Path -LiteralPath $path) -and
                ((Get-Item -LiteralPath $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw "Coverage cleanup refuses linked directories: $path"
            }
        }
        foreach ($path in @($coverageTarget, $coverageOutput)) {
            if (-not $path.StartsWith($targetRoot + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
                throw "Coverage cleanup path escaped the workspace target directory: $path"
            }
        }

        # Bound every directory the full clean command may remove to this workspace.
        $env:CARGO_TARGET_DIR = $targetRoot
        $env:CARGO_LLVM_COV_TARGET_DIR = $coverageTarget
        $env:CARGO_LLVM_COV_BUILD_DIR = $coverageTarget
        $reportDirectory = Join-Path $targetRoot 'coverage'
        New-Item -ItemType Directory -Path $reportDirectory -Force | Out-Null

        # Full clean propagates removal errors. Do not use --workspace: v0.6.21's
        # package-level clean converts cargo clean failures into warnings.
        Invoke-CargoStep 'Reset isolated coverage artifacts' @(
            'llvm-cov', 'clean', '--locked', '--offline'
        )

        # llvm-cov 0.6.21 invokes cargo test --tests, which does not build examples.
        # Build the synthetic process peer in this same isolated target before tests use it.
        Invoke-CargoStep 'Build the local process test peer' @(
            'build', '--package', 'prismlab-runtime', '--example', 'process_fixture',
            '--example', 'pdf_limit_fixture',
            '--target-dir', $coverageTarget, '--locked', '--offline'
        )
        Invoke-CargoStep 'Build the local host test peer' @(
            'build', '--package', 'prismlab-host', '--example', 'host_fixture',
            '--target-dir', $coverageTarget, '--locked', '--offline'
        )
        Invoke-CargoStep 'Build the local conversation test peer' @(
            'build', '--package', 'prismlab-host', '--example', 'channel_fixture',
            '--target-dir', $coverageTarget, '--locked', '--offline'
        )
        Invoke-CargoStep 'Build the stdio bridge used by project integration tests' @(
            'build', '--package', 'prismlab-web', '--bin', 'prismlab-bridge',
            '--bin', 'prismlab-web', '--example', 'pdf_helper_peer',
            '--target-dir', $coverageTarget, '--locked', '--offline'
        )

        # --no-report implies --no-clean; the isolated directories were fully reset above.
        Invoke-CargoStep 'Collect workspace coverage from one offline test run' @(
            'llvm-cov', '--workspace', '--all-features', '--locked', '--offline', '--no-report'
        )
        $failedPackages = [System.Collections.Generic.List[string]]::new()
        foreach ($package in $corePackages) {
            # --package only selects tests, not report files. Exclude all other workspace
            # packages from both the threshold and LCOV, retaining the default tests/ exclusion.
            # v0.6.21's --exclude-from-report uses relative paths, while our source paths
            # remain absolute. Use metadata's absolute package directories instead.
            $excludedPaths = @($workspacePackages | Where-Object { $_.name -ne $package } | ForEach-Object {
                $packageDirectory = [IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($_.manifest_path))
                Get-CoveragePathRegex $packageDirectory
            })
            # Preserve the tool's intended build/dependency exclusion when
            # Windows coverage paths mix slash forms inside CARGO_HOME.
            $excludedPaths += Get-CoveragePathRegex $metadata.target_directory
            # These standalone files are entirely cfg(test) modules. The
            # default tests/ directory rule does not match a tests.rs file.
            $excludedPaths += @(
                'crates/prismlab-host/src/agent_config/resources/tests.rs',
                'crates/prismlab-collaboration/src/material_excerpt/tests.rs',
                'crates/prismlab-web/src/agent_config/resources/tests.rs'
            ) | ForEach-Object { Get-CoveragePathRegex (Join-Path $repositoryRoot $_) }
            $reportArguments = @(
                'llvm-cov', 'report', '--locked', '--offline',
                '--ignore-filename-regex', ($excludedPaths -join '|')
            )
            $threshold = $coreCoverageThresholds[$package]
            $minLines = "$($threshold.Lines)"
            $minFunctions = "$($threshold.Functions)"
            Write-Host "`n==> $package coverage: at least $minLines% lines and $minFunctions% functions"
            $thresholdArguments = $reportArguments + @('--fail-under-lines', $minLines, '--fail-under-functions', $minFunctions)
            Write-Host "cargo $($thresholdArguments -join ' ')"
            & $script:cargoExecutable @thresholdArguments
            $thresholdExit = $LASTEXITCODE
            $reportPath = Join-Path $reportDirectory "$package.lcov"
            Invoke-CargoStep "Export $package coverage from the same test run" (
                $reportArguments + @('--lcov', '--output-path', $reportPath)
            )
            if ($thresholdExit -ne 0) {
                $failedPackages.Add("$package (required >= $minLines% lines, >= $minFunctions% functions)")
            }
            else {
                Write-Host "`n$package coverage passed. Report: $reportPath"
            }
        }
        if ($failedPackages.Count -gt 0) {
            throw "Core crate coverage failed for: $($failedPackages -join '; ')."
        }
        Write-Host "`nAll core coverage gates passed."
    }
    else {
        $workspaceArguments = @('--workspace', '--all-features', '--locked', '--offline')
        Invoke-CargoStep 'Formatting' @('fmt', '--all', '--check')
        Invoke-CargoStep 'Build all targets' (@('build', '--all-targets') + $workspaceArguments)
        Invoke-CargoStep 'Clippy' (@('clippy', '--all-targets') + $workspaceArguments + @('--', '-D', 'warnings'))
        Invoke-CargoStep 'Unit, integration, and documentation tests' (@('test') + $workspaceArguments)
        Invoke-CargoStep 'API documentation (warnings are errors)' (@('doc', '--no-deps') + $workspaceArguments)
        Write-Host "`nQuality checks passed."
    }
}
catch {
    [Console]::Error.WriteLine("PrismLab check failed: $($_.Exception.Message)")
    exit 1
}
finally {
    foreach ($name in $previousEnvironment.Keys) {
        [Environment]::SetEnvironmentVariable($name, $previousEnvironment[$name])
    }
    Pop-Location
}
