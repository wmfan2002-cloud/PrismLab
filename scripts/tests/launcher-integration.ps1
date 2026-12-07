#Requires -Version 7.0
<# Runs only an isolated copy of a supplied lifecycle-enabled backend. No Agent is configured. #>
[CmdletBinding()]
param([Parameter(Mandatory)][string]$BinaryDirectory, [string]$EvidenceDirectory)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
if (-not $IsWindows) { throw 'This fixture verifies Windows WMI and Job behavior.' }
. (Join-Path $PSScriptRoot '../lib/launcher.ps1')
Add-Type -Path (Join-Path $PSScriptRoot 'launcher-fixture.cs')
if (-not $EvidenceDirectory) { $EvidenceDirectory = Join-Path $PSScriptRoot "../../target/launcher-tests/integration-$([Guid]::NewGuid().ToString('N'))" }
$EvidenceDirectory = [IO.Path]::GetFullPath($EvidenceDirectory)
if (Test-Path -LiteralPath $EvidenceDirectory) { throw 'Choose a new evidence directory for this integration fixture.' }
$root = Join-Path $EvidenceDirectory '中文 配套仓库 & (fixture)'
foreach ($directory in @('scripts/lib', 'target/debug', 'web/dist')) { [IO.Directory]::CreateDirectory((Join-Path $root $directory)) | Out-Null }
Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../start-web.ps1') -Destination (Join-Path $root 'scripts/start-web.ps1')
Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../lib/launcher.ps1') -Destination (Join-Path $root 'scripts/lib/launcher.ps1')
foreach ($name in @('prismlab-web.exe', 'prismlab-bridge.exe')) { Copy-Item -LiteralPath (Join-Path $BinaryDirectory $name) -Destination (Join-Path $root "target/debug/$name") }
Set-Content -LiteralPath (Join-Path $root 'web/dist/index.html') -Value '<!doctype html><title>isolated launcher fixture</title>' -Encoding utf8
$launcher = Join-Path $root 'scripts/start-web.ps1'
$pwsh = (Get-Command pwsh -CommandType Application).Source
$passed = [Collections.Generic.List[string]]::new()
$services = [Collections.Generic.List[object]]::new()
$callers = [Collections.Generic.List[object]]::new()
$projectPaths = [Collections.Generic.List[object]]::new()
$job = $null

function Assert-True([bool]$Condition, [string]$Message) { if (-not $Condition) { throw $Message } }
function Start-Caller([string]$File, [string[]]$Arguments) {
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $pwsh; $start.WorkingDirectory = $root; $start.UseShellExecute = $false; $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true; $start.RedirectStandardOutput = $true; $start.RedirectStandardError = $true
    foreach ($argument in @('-NoProfile', '-File', $File) + $Arguments) { $start.ArgumentList.Add($argument) }
    $child = [Diagnostics.Process]::new(); $child.StartInfo = $start
    Assert-True ($child.Start()) 'Fixture caller did not start.'
    $result = @{ Process = $child; Out = $child.StandardOutput.ReadToEndAsync(); Error = $child.StandardError.ReadToEndAsync() }
    $callers.Add($result)
    return $result
}
function Complete-Caller([hashtable]$Caller, [string]$Name) {
    Assert-True ($Caller.Process.WaitForExit(45000)) "$Name launcher did not return."
    $output = $Caller.Out.GetAwaiter().GetResult() + $Caller.Error.GetAwaiter().GetResult()
    Set-Content -LiteralPath (Join-Path $EvidenceDirectory "$Name.log") -Value $output -Encoding utf8
    Assert-True ($Caller.Process.ExitCode -eq 0) "$Name launcher failed; see its fixture log."
    return $output
}
function New-ProjectPaths([string]$Name) {
    $workspace = Join-Path $EvidenceDirectory "$Name/共享 研究 & (任务)"
    $private = Join-Path $EvidenceDirectory "$Name/private state"
    foreach ($directory in @($workspace, $private)) { [IO.Directory]::CreateDirectory($directory) | Out-Null }
    $paths = @{ Workspace = $workspace; Private = $private }
    $projectPaths.Add($paths)
    return $paths
}
function Wait-Owner([hashtable]$Paths) {
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    while ([DateTime]::UtcNow -lt $deadline) {
        $connection = Get-PrismLiveService $Paths.Private $Paths.Workspace 'fixture'
        if ($connection) {
            $record = Read-PrismJsonFile (Join-Path $Paths.Private 'web-service.json')
            $process = [Diagnostics.Process]::GetProcessById([int]$record.pid)
            $null = $process.Handle
            $executable = Get-PrismPathIdentity $process.MainModule.FileName
            Assert-True ($executable.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase)) 'Fixture publication points outside its owned repository.'
            Assert-True (Test-PrismSamePath $executable $record.executable) 'Fixture PID is not its published executable.'
            $owner = @{ Connection = $connection; Record = $record; Process = $process; Paths = $Paths }
            $services.Add($owner)
            return $owner
        }
        Start-Sleep -Milliseconds 50
    }
    throw 'Fixture service did not publish a live matching identity.'
}
function Invoke-FixtureApi([hashtable]$Owner, [string]$Path, $Body) {
    $handler = [Net.Http.HttpClientHandler]::new(); $handler.UseProxy = $false; $handler.AllowAutoRedirect = $false
    $client = [Net.Http.HttpClient]::new($handler); $client.Timeout = [TimeSpan]::FromSeconds(10)
    $method = if ($null -eq $Body) { [Net.Http.HttpMethod]::Get } else { [Net.Http.HttpMethod]::Post }
    $request = [Net.Http.HttpRequestMessage]::new($method, "$($Owner.Connection.Authority)$Path")
    $request.Headers.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer', $Owner.Connection.Token)
    if ($null -ne $Body) { $request.Content = [Net.Http.StringContent]::new(($Body | ConvertTo-Json -Depth 8 -Compress), [Text.Encoding]::UTF8, 'application/json') }
    $response = $null
    try {
        $response = $client.SendAsync($request).GetAwaiter().GetResult()
        Assert-True $response.IsSuccessStatusCode "Fixture API failed with HTTP $([int]$response.StatusCode)."
        return $response.Content.ReadAsStringAsync().GetAwaiter().GetResult() | ConvertFrom-Json -AsHashtable
    }
    finally { if ($response) { $response.Dispose() }; $request.Dispose(); $client.Dispose() }
}
function Stop-Owner([hashtable]$Owner) {
    if ($Owner.Process.HasExited) { return }
    $snapshot = Invoke-FixtureApi $Owner '/api/v1/service' $null
    if ($snapshot.phase -eq 'running') {
        $command = 'exit-' + [Guid]::NewGuid().ToString('N')
        $snapshot = Invoke-FixtureApi $Owner '/api/v1/service/shutdown' @{
            command_id = $command; service_id = $snapshot.service_id; expected_version = $snapshot.version
            project_ids = @($snapshot.projects | ForEach-Object { $_.project_id })
        }
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while ($snapshot.phase -eq 'stopping' -and [DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 50
        $snapshot = Invoke-FixtureApi $Owner '/api/v1/service' $null
    }
    Assert-True ($snapshot.phase -eq 'ready_to_exit') 'Fixture shutdown was not fully confirmed.'
    Assert-True (@($snapshot.shutdown.projects | Where-Object { -not $_.paused -or $_.closure -ne 'confirmed' }).Count -eq 0) 'Fixture shutdown did not pause and close every Project.'
    $null = Invoke-FixtureApi $Owner "/api/v1/service/shutdown/$($snapshot.shutdown.command_id)/finish" @{
        service_id = $snapshot.service_id; acknowledge_unconfirmed = $false
    }
    Assert-True ($Owner.Process.WaitForExit(15000)) 'The fixture process did not exit after the confirmed finish.'
    Assert-True ($Owner.Process.ExitCode -eq 0) 'The fixture process reported an unsuccessful shutdown.'
    Assert-True (-not (Test-Path -LiteralPath $Owner.Connection.ReadyFile)) 'The fixture ready file was not removed.'
    $record = Read-PrismJsonFile (Join-Path $Owner.Paths.Private 'web-service.json')
    Assert-True ($record.service_id -ceq $Owner.Connection.ServiceId) 'The owner publication was lost or changed on shutdown.'
    $last = Read-PrismJsonFile (Join-Path $Owner.Paths.Private 'web-last-shutdown.json')
    Assert-True ($last.service_id -ceq $Owner.Connection.ServiceId) 'The durable shutdown receipt is missing.'
}

try {
    $paths = New-ProjectPaths 'job-survival'
    $signal = Join-Path $EvidenceDirectory 'caller-go'
    $result = Join-Path $EvidenceDirectory 'caller-launched.json'
    $caller = Start-Caller (Join-Path $PSScriptRoot 'launcher-job-caller.ps1') @(
        '-Launcher', $launcher, '-Workspace', $paths.Workspace, '-PrivateState', $paths.Private, '-Signal', $signal, '-Result', $result)
    $job = [PrismLab.Launcher.Tests.CallerJob]::new()
    $job.Assign($caller.Process)
    Set-Content -LiteralPath $signal -Value 'go' -Encoding utf8
    $owner = Wait-Owner $paths
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while (-not (Test-Path -LiteralPath $result) -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 50 }
    Assert-True (Test-Path -LiteralPath $result) 'The caller did not finish the background launcher.'
    $native = Get-CimInstance -ClassName Win32_Process -Filter "ProcessId = $($owner.Process.Id)"
    Assert-True ($native.CommandLine -notmatch '--parent-stdin') 'Background service retained the foreground lifetime flag.'
    Assert-True ($native.ParentProcessId -ne $caller.Process.Id) 'Background service is still a direct caller child.'
    $job.Dispose(); $job = $null
    Assert-True ($caller.Process.WaitForExit(5000)) 'Disposing the fixture Job did not terminate its caller.'
    Start-Sleep -Milliseconds 300
    $alive = Invoke-FixtureApi $owner '/api/v1/service' $null
    Assert-True ($alive.service_id -ceq $owner.Connection.ServiceId) 'The service did not survive destruction of the caller Job.'
    $passed.Add('direct_exe_background_survives_caller_job')

    $before = @(Get-ChildItem -LiteralPath (Join-Path $root 'target/launcher-runs') -Directory).Count
    # No node_modules exists here: success without SkipBuild proves identity reuse
    # occurs before either dependency checks or building/copying a new candidate.
    $repeat = Start-Caller $launcher @('-Workspace', $paths.Workspace, '-PrivateState', $paths.Private, '-Project', 'fixture', '-Port', '0', '-NoBrowser', '-Background')
    $repeatOutput = Complete-Caller $repeat 'reconnect-before-build'
    Assert-True (-not $repeatOutput.Contains($owner.Connection.Token)) 'Launcher output disclosed its access token.'
    $after = @(Get-ChildItem -LiteralPath (Join-Path $root 'target/launcher-runs') -Directory).Count
    Assert-True ($before -eq $after) 'Reconnection copied an unnecessary candidate.'
    Assert-True ((Invoke-FixtureApi $owner '/api/v1/service' $null).service_id -ceq $alive.service_id) 'Reconnection replaced the service.'
    $passed.Add('repeat_start_reuses_owner_before_build')
    Stop-Owner $owner
    $passed.Add('api_finish_exits_cleans_ready_and_retains_receipt')

    $restart = Start-Caller $launcher @('-Workspace', $paths.Workspace, '-PrivateState', $paths.Private, '-Project', 'fixture', '-Port', '0', '-NoBrowser', '-SkipBuild', '-Background')
    $null = Complete-Caller $restart 'restart-stale-publication'
    $restarted = Wait-Owner $paths
    Assert-True ($restarted.Connection.ServiceId -cne $owner.Connection.ServiceId) 'Restart reused the former boot identity.'
    $snapshot = Invoke-FixtureApi $restarted '/api/v1/service' $null
    Assert-True ($snapshot.last_shutdown.service_id -ceq $owner.Connection.ServiceId) 'Restart lost the previous shutdown result.'
    Stop-Owner $restarted
    $passed.Add('stale_publication_restart_releases_authoritative_lease')

    $parallelPaths = New-ProjectPaths 'concurrent'
    $arguments = @('-Workspace', $parallelPaths.Workspace, '-PrivateState', $parallelPaths.Private, '-Project', 'fixture', '-Port', '0', '-NoBrowser', '-SkipBuild', '-Background')
    $first = Start-Caller $launcher $arguments
    $second = Start-Caller $launcher $arguments
    $firstOutput = Complete-Caller $first 'concurrent-first'
    $secondOutput = Complete-Caller $second 'concurrent-second'
    $parallelOwner = Wait-Owner $parallelPaths
    Assert-True ($firstOutput.Contains($parallelOwner.Connection.Authority) -and $secondOutput.Contains($parallelOwner.Connection.Authority)) 'Concurrent launchers did not connect the same owner.'
    Assert-True (-not $firstOutput.Contains($parallelOwner.Connection.Token) -and -not $secondOutput.Contains($parallelOwner.Connection.Token)) 'Concurrent launcher output disclosed a token.'
    Stop-Owner $parallelOwner
    $passed.Add('concurrent_launches_resolve_to_single_owner')

    $foregroundPaths = New-ProjectPaths 'foreground'
    $foreground = Start-Caller $launcher @('-Workspace', $foregroundPaths.Workspace, '-PrivateState', $foregroundPaths.Private, '-Project', 'fixture', '-Port', '0', '-NoBrowser', '-SkipBuild')
    $foregroundOwner = Wait-Owner $foregroundPaths
    Assert-True (-not $foreground.Process.HasExited) 'Foreground launcher did not retain ownership.'
    $native = Get-CimInstance -ClassName Win32_Process -Filter "ProcessId = $($foregroundOwner.Process.Id)"
    Assert-True ($native.CommandLine -match '--parent-stdin') 'Foreground launch lost its parent-stdin contract.'
    Stop-Owner $foregroundOwner
    $null = Complete-Caller $foreground 'foreground-api-exit'
    $passed.Add('foreground_owner_and_api_exit')

    $stdinPaths = New-ProjectPaths 'parent-stdin'
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $owner.Record.executable; $start.WorkingDirectory = $root
    $start.UseShellExecute = $false; $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true; $start.RedirectStandardOutput = $true; $start.RedirectStandardError = $true
    foreach ($argument in @('--workspace', $stdinPaths.Workspace, '--private-state', $stdinPaths.Private, '--project', 'fixture', '--port', '0', '--web-dir', $owner.Record.web_dir, '--ready-file', (Join-Path $stdinPaths.Private 'web-ready-stdin.json'), '--parent-stdin')) { $start.ArgumentList.Add($argument) }
    $stdinProcess = [Diagnostics.Process]::new(); $stdinProcess.StartInfo = $start
    Assert-True ($stdinProcess.Start()) 'The parent-stdin fixture did not start.'
    $stdinCaller = @{ Process = $stdinProcess; Out = $stdinProcess.StandardOutput.ReadToEndAsync(); Error = $stdinProcess.StandardError.ReadToEndAsync() }
    $callers.Add($stdinCaller)
    $stdinOwner = Wait-Owner $stdinPaths
    $stdinProcess.StandardInput.Close()
    Assert-True ($stdinProcess.WaitForExit(15000)) 'Closing parent stdin did not stop the foreground backend.'
    Assert-True ($stdinProcess.ExitCode -eq 0) 'The foreground backend did not exit cleanly.'
    Assert-True (-not (Test-Path -LiteralPath $stdinOwner.Connection.ReadyFile)) 'Parent-stdin exit retained its ready file.'
    $last = Read-PrismJsonFile (Join-Path $stdinPaths.Private 'web-last-shutdown.json')
    Assert-True (@($last.projects | Where-Object { -not $_.paused -or $_.closure -ne 'confirmed' }).Count -eq 0) 'Parent-stdin exit did not persist a confirmed pause.'
    $passed.Add('foreground_parent_stdin_graceful_shutdown')

    @{ passed = $passed.ToArray(); count = $passed.Count; native_model_calls = 0; completed_at = [DateTimeOffset]::Now.ToString('o')
       services = @($services | ForEach-Object { @{ service_id = $_.Connection.ServiceId; pid = $_.Process.Id; exited = $_.Process.HasExited } })
    } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $EvidenceDirectory 'result.json') -Encoding utf8
    Write-Host "Launcher integration fixtures passed: $($passed.Count). Evidence: $EvidenceDirectory"
}
finally {
    if ($job) { $job.Dispose() }
    # If a readiness assertion failed, a WMI-created fixture can outlive its
    # caller. Recover only a publication beneath our new fixture directory and
    # an exact copied executable before considering cleanup of that process.
    foreach ($paths in $projectPaths) {
        $untracked = $null
        try {
            $record = Read-PrismJsonFile (Join-Path $paths.Private 'web-service.json')
            if ($null -eq $record -or @($services | Where-Object { $_.Connection.ServiceId -ceq $record.service_id }).Count -gt 0) { continue }
            $untracked = [Diagnostics.Process]::GetProcessById([int]$record.pid); $null = $untracked.Handle
            $actual = Get-PrismPathIdentity $untracked.MainModule.FileName
            if ($actual.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase) -and (Test-PrismSamePath $actual $record.executable)) {
                $connection = Get-PrismReadyConnection $record.ready_file $paths.Workspace 'fixture' $record.service_id
                if ($connection) { $services.Add(@{ Connection = $connection; Record = $record; Process = $untracked; Paths = $paths }); $untracked = $null }
                elseif (-not $untracked.WaitForExit(5000)) { $untracked.Kill($true); $untracked.WaitForExit() }
            }
        }
        catch { Write-Warning 'An unready fixture publication could not be recovered for cleanup; inspect this evidence directory.' }
        finally { if ($untracked) { $untracked.Dispose() } }
    }
    foreach ($owner in $services) {
        if (-not $owner.Process.HasExited) {
            try { Stop-Owner $owner } catch {
                # The Process handle was checked against this fixture's private
                # publication and copied executable. Never terminate other PIDs.
                if (-not $owner.Process.HasExited) { $owner.Process.Kill($true); $owner.Process.WaitForExit() }
            }
        }
        $owner.Process.Dispose()
    }
    foreach ($caller in $callers) {
        if (-not $caller.Process.HasExited) { $caller.Process.Kill($true); $caller.Process.WaitForExit() }
        $caller.Process.Dispose()
    }
}
