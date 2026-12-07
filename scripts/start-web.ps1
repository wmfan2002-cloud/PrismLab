#Requires -Version 7.0
<#
.SYNOPSIS
Connect to an existing PrismLab service, or build and start a new local service.
.EXAMPLE
pwsh -NoProfile -File ./scripts/start-web.ps1
.EXAMPLE
pwsh -NoProfile -File ./scripts/start-web.ps1 -Background -Workspace D:/research/project -Project my-research
#>
[CmdletBinding()]
param(
    [string]$Workspace,
    [string]$PrivateState,
    [ValidatePattern('^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$')]
    [string]$Project = 'first-lab',
    [ValidateRange(0, 65535)]
    [int]$Port = 3847,
    [switch]$NoBrowser,
    [switch]$SkipBuild,
    [switch]$Background
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
. (Join-Path $PSScriptRoot 'lib/launcher.ps1')
$repositoryRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$dataRoot = [Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
if (-not $dataRoot) { throw 'A local application-data directory is required. Specify a supported local environment.' }
if ($Background -and -not $IsWindows) { throw '-Background currently requires Windows; foreground startup remains available.' }
$labRoot = Join-Path $dataRoot 'PrismLab'
# Channels are user-scoped and shared across Projects. The service creates and
# secures this directory; it is not part of a Project's private state.
$agentConfigRoot = Join-Path $labRoot 'agent-config'
if (-not $Workspace) { $Workspace = Join-Path $labRoot "workspaces/$Project" }
if (-not $PrivateState) { $PrivateState = Join-Path $labRoot "state/$Project" }
function Resolve-FileSystemPath([string]$Path) {
    $provider = $null
    $drive = $null
    $resolved = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath(
        $Path, [ref]$provider, [ref]$drive)
    if ($provider.Name -ne 'FileSystem') { throw 'Workspace and private state must be filesystem paths.' }
    return $resolved
}
$Workspace = Resolve-FileSystemPath $Workspace
$PrivateState = Resolve-FileSystemPath $PrivateState
foreach ($directory in @($Workspace, $PrivateState)) { [IO.Directory]::CreateDirectory($directory) | Out-Null }
$Workspace = (Resolve-Path -LiteralPath $Workspace).Path
$PrivateState = (Resolve-Path -LiteralPath $PrivateState).Path
$suffix = if ($IsWindows) { '.exe' } else { '' }
$process = $null
$ownedForeground = $false
$buildLock = $null

function Show-PrismConnection([hashtable]$Connection, [string]$Message) {
    Write-Host "PrismLab Web: $($Connection.Authority)/"
    Write-Host "Workspace: $Workspace"
    Write-Host "Private connection file: $($Connection.ReadyFile)"
    if ($Connection.Phase -eq 'running') { Write-Host $Message }
    else { Write-Host "The matching service is '$($Connection.Phase)'. Reopen its page to inspect or finish shutdown; no new service or execution was started." }
    if (-not $NoBrowser -and $Connection.Phase -ne 'exiting') {
        # Explicit interactive page; this is not the hidden service/helper.
        Start-Process -FilePath $Connection.Url | Out-Null
    }
}

Push-Location -LiteralPath $repositoryRoot
try {
    $connection = Get-PrismLiveService $PrivateState $Workspace $Project
    if ($connection) {
        Show-PrismConnection $connection 'Connected to the existing service. This launcher does not own or stop it.'
        return
    }

    $target = Join-Path $repositoryRoot 'target'
    [IO.Directory]::CreateDirectory($target) | Out-Null
    if ((Get-Item -LiteralPath $target -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'The launcher target directory must not be a linked path.'
    }
    $buildLock = Enter-PrismBuildLock (Join-Path $target '.launcher-build.lock')
    # Another launcher may have published a service while this caller waited.
    $connection = Get-PrismLiveService $PrivateState $Workspace $Project
    if ($connection) {
        Show-PrismConnection $connection 'Connected to the existing service. This launcher does not own or stop it.'
        return
    }
    if ($SkipBuild) {
        $binarySource = Join-Path $repositoryRoot "target/debug/prismlab-web$suffix"
        $bridgeSource = Join-Path $repositoryRoot "target/debug/prismlab-bridge$suffix"
        $webSource = Join-Path $repositoryRoot 'web/dist'
    }
    else {
        if (-not (Test-Path -LiteralPath (Join-Path $repositoryRoot 'web/node_modules') -PathType Container)) {
            throw 'Frontend dependencies are missing. Run: npm --prefix web ci'
        }
        $cache = Join-Path $target 'launcher-build'
        $rustCache = Join-Path $cache 'rust'
        $webSource = Join-Path $cache 'web'
        foreach ($directory in @($cache, $rustCache, $webSource)) {
            [IO.Directory]::CreateDirectory($directory) | Out-Null
            if ((Get-Item -LiteralPath $directory -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw 'Launcher build directories must not be linked paths.'
            }
        }
        $npmCommand = if ($IsWindows) { 'npm.cmd' } else { 'npm' }
        $npm = (Get-Command $npmCommand -ErrorAction Stop).Source
        & $npm --prefix web run build -- --outDir $webSource --emptyOutDir
        if ($LASTEXITCODE -ne 0) { throw 'Web build failed.' }
        & cargo build --package prismlab-web --bins --jobs 1 --locked --offline --target-dir $rustCache
        if ($LASTEXITCODE -ne 0) { throw 'Rust service build failed. Prepare missing dependencies explicitly with cargo fetch --locked.' }
        $binarySource = Join-Path $rustCache "debug/prismlab-web$suffix"
        $bridgeSource = Join-Path $rustCache "debug/prismlab-bridge$suffix"
    }
    if (-not (Test-Path -LiteralPath $binarySource -PathType Leaf) -or
        -not (Test-Path -LiteralPath $bridgeSource -PathType Leaf) -or
        -not (Test-Path -LiteralPath (Join-Path $webSource 'index.html') -PathType Leaf)) {
        throw 'Built service, Agent bridge or Web assets are missing. Run this launcher without -SkipBuild.'
    }
    # A service runs only this immutable copy, never the shared build cache.
    $runs = Join-Path $target 'launcher-runs'
    [IO.Directory]::CreateDirectory($runs) | Out-Null
    if ((Get-Item -LiteralPath $runs -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Launcher candidate directories must not be linked paths.'
    }
    $candidate = Join-Path $runs ([Guid]::NewGuid().ToString('N'))
    [IO.Directory]::CreateDirectory($candidate) | Out-Null
    $binary = Join-Path $candidate "prismlab-web$suffix"
    Copy-Item -LiteralPath $binarySource -Destination $binary
    Copy-Item -LiteralPath $bridgeSource -Destination (Join-Path $candidate "prismlab-bridge$suffix")
    $webDirectory = Join-Path $candidate 'web'
    Copy-Item -LiteralPath $webSource -Destination $webDirectory -Recurse
    $buildLock.Unlock(0, 1)
    $buildLock.Dispose()
    $buildLock = $null

    # Publication is rechecked immediately before spawn. WorkspaceLease is the
    # final arbiter if two callers race after this check.
    $connection = Get-PrismLiveService $PrivateState $Workspace $Project
    if ($connection) {
        Show-PrismConnection $connection 'Connected to the existing service. This launcher does not own or stop it.'
        return
    }
    $readyFile = Join-Path $PrivateState "web-ready-$([Guid]::NewGuid().ToString('N')).json"
    $arguments = @('--workspace', $Workspace, '--private-state', $PrivateState,
        '--project', $Project, '--web-dir', $webDirectory, '--port', "$Port", '--ready-file', $readyFile,
        '--agent-config-root', $agentConfigRoot)
    $stderr = $null
    $stdout = $null
    if ($Background) {
        $nativePid = Start-PrismBackgroundProcess $binary $arguments $repositoryRoot
        try { $process = [Diagnostics.Process]::GetProcessById($nativePid); $null = $process.Handle }
        catch { $process = $null } # It may have lost a WorkspaceLease race and exited.
    }
    else {
        $start = [Diagnostics.ProcessStartInfo]::new()
        $start.FileName = $binary
        $start.WorkingDirectory = $repositoryRoot
        $start.UseShellExecute = $false
        $start.CreateNoWindow = $true
        $start.RedirectStandardInput = $true
        $start.RedirectStandardOutput = $true
        $start.RedirectStandardError = $true
        foreach ($argument in @($arguments) + @('--parent-stdin')) { $start.ArgumentList.Add($argument) }
        $process = [Diagnostics.Process]::new()
        $process.StartInfo = $start
        if (-not $process.Start()) { throw 'Could not start the local Web service.' }
        $ownedForeground = $true
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    $connection = $null
    $exitDetail = $null
    while ([DateTime]::UtcNow -lt $deadline) {
        # Read only the record named by the owner, never the newest ready file.
        $observation = Get-PrismLaunchObservation $PrivateState $Workspace $Project $readyFile
        $connection = $observation.Connection
        if ($connection) { break }
        if ($observation.Failure) { $exitDetail = $observation.Failure }
        if ($process -and $process.HasExited -and $null -eq $exitDetail) {
            if ($stderr) { $exitDetail = $stderr.GetAwaiter().GetResult().Trim() }
            # A losing contender can exit before the winning owner publishes
            # its ready record. Keep the same bounded identity-check window.
        }
        Start-Sleep -Milliseconds 100
    }
    if (-not $connection) {
        throw (Get-PrismUnconfirmedLaunchMessage $exitDetail)
    }
    if (-not (Test-PrismSamePath $connection.ReadyFile $readyFile)) {
        Show-PrismConnection $connection 'Another launcher owns this workspace. Connected to its verified service.'
        return
    }
    Write-Host "Candidate: $candidate"
    if ($Background) {
        Show-PrismConnection $connection 'The service runs in the background. Use Exit Lab in the page to stop it; closing this launcher or browser does not stop tasks.'
        return
    }
    Show-PrismConnection $connection 'Keep this launcher open. Ctrl+C stops its server; saved tasks remain.'
    while (-not $process.WaitForExit(500)) { }
    if ($process.ExitCode -ne 0) {
        $detail = $stderr.GetAwaiter().GetResult().Trim()
        throw "Web service exited with code $($process.ExitCode). $detail"
    }
    $null = $stdout.GetAwaiter().GetResult()
}
finally {
    if ($buildLock) { $buildLock.Unlock(0, 1); $buildLock.Dispose() }
    if ($process) {
        if ($ownedForeground -and -not $process.HasExited) {
            $process.StandardInput.Close()
            if (-not $process.WaitForExit(5000)) {
                $process.Kill($true) # Only the foreground child held by this launcher.
                $process.WaitForExit()
            }
        }
        $process.Dispose()
    }
    # Publication cleanup belongs to the service and is checked against its boot.
    Pop-Location
}
