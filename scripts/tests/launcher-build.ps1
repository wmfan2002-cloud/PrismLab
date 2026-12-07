#Requires -Version 7.0
<# Exercise the public build path in a new, empty Project. No Agent is configured. #>
[CmdletBinding()]
param([string]$EvidenceDirectory)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../lib/launcher.ps1')
$repository = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
if (-not $EvidenceDirectory) { $EvidenceDirectory = Join-Path $repository "target/launcher-tests/build-$([Guid]::NewGuid().ToString('N'))" }
$EvidenceDirectory = [IO.Path]::GetFullPath($EvidenceDirectory)
if (Test-Path -LiteralPath $EvidenceDirectory) { throw 'Choose a new build-fixture directory.' }
$workspace = Join-Path $EvidenceDirectory 'workspace'
$private = Join-Path $EvidenceDirectory 'private'
[IO.Directory]::CreateDirectory($EvidenceDirectory) | Out-Null
$project = 'launcher-build-fixture'
$launcher = Join-Path $PSScriptRoot '../start-web.ps1'
$connection = $null
$process = $null
function Call-Api([string]$Path, $Body) {
    $arguments = @{ Uri = "$($connection.Authority)$Path"; Headers = @{ Authorization = "Bearer $($connection.Token)" }; TimeoutSec = 15; MaximumRedirection = 0; NoProxy = $true }
    if ($null -ne $Body) { $arguments.Method = 'Post'; $arguments.ContentType = 'application/json'; $arguments.Body = $Body | ConvertTo-Json -Depth 8 -Compress }
    return Invoke-RestMethod @arguments
}
function Finish-Service {
    if ($null -eq $connection -or $null -eq $process -or $process.HasExited) { return }
    $state = Call-Api '/api/v1/service' $null
    if ($state.phase -eq 'running') {
        $state = Call-Api '/api/v1/service/shutdown' @{
            command_id = 'exit-build-fixture'; service_id = $state.service_id; expected_version = $state.version
            project_ids = @($state.projects | ForEach-Object project_id)
        }
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while ($state.phase -eq 'stopping' -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 50; $state = Call-Api '/api/v1/service' $null }
    if ($state.phase -ne 'ready_to_exit') { throw 'The build-fixture service did not confirm shutdown.' }
    $null = Call-Api "/api/v1/service/shutdown/$($state.shutdown.command_id)/finish" @{ service_id = $state.service_id; acknowledge_unconfirmed = $false }
    if (-not $process.WaitForExit(15000) -or $process.ExitCode -ne 0) { throw 'The build-fixture process did not exit successfully.' }
}
try {
    $log = & $launcher -Workspace $workspace -PrivateState $private -Project $project -Port 0 -Background -NoBrowser *>&1
    $log | Set-Content -LiteralPath (Join-Path $EvidenceDirectory 'build-and-launch.log') -Encoding utf8
    $connection = Get-PrismLiveService $private $workspace $project
    if (-not $connection) { throw 'The normal build path did not start a verified service.' }
    $record = Read-PrismJsonFile (Join-Path $private 'web-service.json')
    $process = [Diagnostics.Process]::GetProcessById([int]$record.pid); $null = $process.Handle
    $executable = Get-PrismPathIdentity $process.MainModule.FileName
    $candidateRoot = Join-Path $repository 'target/launcher-runs'
    if (-not $executable.StartsWith($candidateRoot + '\', [StringComparison]::OrdinalIgnoreCase) -or -not (Test-PrismSamePath $executable $record.executable)) {
        $process.Dispose(); $process = $null
        throw 'The build-fixture process is not running its immutable candidate.'
    }
    if (($log -join "`n").Contains($connection.Token)) { throw 'The launcher log disclosed its token.' }
    $state = Call-Api '/api/v1/service' $null
    $state = Call-Api '/api/v1/service/shutdown' @{
        command_id = 'exit-build-fixture'; service_id = $state.service_id; expected_version = $state.version
        project_ids = @($state.projects | ForEach-Object project_id)
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while ($state.phase -eq 'stopping' -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 50; $state = Call-Api '/api/v1/service' $null }
    if ($state.phase -ne 'ready_to_exit') { throw 'The fixture did not reach the recovery-only connection phase.' }
    $reconnect = & $launcher -Workspace $workspace -PrivateState $private -Project $project -Port 0 -Background -NoBrowser *>&1
    $reconnect | Set-Content -LiteralPath (Join-Path $EvidenceDirectory 'ready-to-exit-reconnect.log') -Encoding utf8
    if (($reconnect -join "`n") -notmatch 'ready_to_exit' -or ($reconnect -join "`n").Contains($connection.Token)) {
        throw 'The launcher did not safely expose the existing shutdown page.'
    }
    $after = Read-PrismJsonFile (Join-Path $private 'web-service.json')
    if ($after.service_id -cne $connection.ServiceId) { throw 'A shutdown-page reconnect replaced the owner.' }
    Finish-Service
    if (Test-Path -LiteralPath $connection.ReadyFile) { throw 'The build-fixture ready file remained after exit.' }
    @{ passed = @('normal_build_cache_and_immutable_candidate', 'ready_to_exit_reconnect_without_restart', 'confirmed_api_shutdown')
        service_id = $connection.ServiceId; candidate = $record.executable; web_dir = $record.web_dir
        exited = $process.HasExited; native_model_calls = 0; completed_at = [DateTimeOffset]::Now.ToString('o')
    } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $EvidenceDirectory 'result.json') -Encoding utf8
    Write-Host "Launcher normal-build fixture passed. Evidence: $EvidenceDirectory"
}
finally {
    if ($process) {
        if (-not $process.HasExited) {
            try { Finish-Service } catch { if (-not $process.HasExited) { $process.Kill($true); $process.WaitForExit() } }
        }
        $process.Dispose()
    }
}
