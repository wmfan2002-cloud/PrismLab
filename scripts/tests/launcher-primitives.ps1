#Requires -Version 7.0
[CmdletBinding()]
param([string]$EvidenceDirectory)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
if (-not $IsWindows) { throw 'These launcher fixtures verify the Windows background path.' }
. (Join-Path $PSScriptRoot '../lib/launcher.ps1')
Add-Type -Path (Join-Path $PSScriptRoot 'launcher-fixture.cs')
if (-not $EvidenceDirectory) { $EvidenceDirectory = Join-Path $PSScriptRoot "../../target/launcher-tests/primitives-$([Guid]::NewGuid().ToString('N'))" }
$EvidenceDirectory = [IO.Path]::GetFullPath($EvidenceDirectory)
[IO.Directory]::CreateDirectory($EvidenceDirectory) | Out-Null
$workspace = Join-Path $EvidenceDirectory '中文 项目 & (local)'
$private = Join-Path $EvidenceDirectory 'private state'
foreach ($directory in @($workspace, $private)) { [IO.Directory]::CreateDirectory($directory) | Out-Null }
$passed = [Collections.Generic.List[string]]::new()
function Assert-True([bool]$Condition, [string]$Message) { if (-not $Condition) { throw $Message } }
function Assert-Throws([scriptblock]$Action, [string]$Message) {
    $failed = $false
    try { & $Action | Out-Null } catch { $failed = $true }
    Assert-True $failed $Message
}
function Save-Json($Value, [string]$Path) { $Value | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $Path -Encoding utf8 }

$values = @('C:\fixture.exe', '', 'simple', 'with spaces', '中文路径', '"', '\', '\\', 'ends\', 'embedded\"quote', 'a;b&c|d%PATH%', 'C:\中文 目录\', "tab`tvalue", "line`nvalue")
$parsed = [PrismLab.Launcher.Tests.WindowsArguments]::Parse((Join-PrismWindowsCommandLine $values))
Assert-True ($parsed.Length -eq $values.Length) 'Windows argument count changed.'
for ($index = 0; $index -lt $values.Length; $index++) { Assert-True ($parsed[$index] -ceq $values[$index]) "Windows argument $index changed." }
Assert-Throws { ConvertTo-PrismWindowsArgument "bad$([char]0)value" } 'Null argument was accepted.'
Assert-Throws { Join-PrismWindowsCommandLine @('fixture.exe', ('x' * 32767)) } 'Oversize native command line was accepted.'
$passed.Add('windows_argv_roundtrip_and_rejection')

Assert-True (Test-PrismSamePath $workspace ('\\?\' + $workspace)) 'Canonical Windows prefix changed identity.'
Assert-Throws { Get-PrismPathIdentity 'relative/path' } 'Relative identity was accepted.'
$token = 'a' * 64 # Public fixture token, never a real service credential.
$readyPath = Join-Path $private 'web-ready-fixture.json'
$recordPath = Join-Path $private 'web-service.json'
$service = @{ service_id = 'service-fixture'; project_id = 'fixture'; workspace = $workspace; phase = 'running' }
$record = @{ schema_version = 1; service_id = 'service-fixture'; pid = 1; started_at_ms = 1; ready_file = $readyPath; project_id = 'fixture'; workspace = $workspace }
$http = [PrismLab.Launcher.Tests.LocalHttp]::new(($service | ConvertTo-Json -Compress))
try {
    $ready = @{ url = "http://127.0.0.1:$($http.Port)/#token=$token"; service_id = 'service-fixture'; project_id = 'fixture'; workspace = $workspace }
    Save-Json $ready $readyPath
    Assert-True ($null -eq (Get-PrismLiveService $private $workspace 'fixture')) 'A stray ready file was selected without an owner publication.'
    Save-Json $record $recordPath
    $connection = Get-PrismLiveService $private $workspace 'fixture'
    Assert-True ($connection.ServiceId -ceq 'service-fixture') 'Matching owner was not reused.'
    Assert-True ($http.Requests -eq 1) 'Identity request was not sent exactly once.'
    Assert-Throws { Get-PrismLiveService $private $workspace 'another' } 'Wrong Project was accepted.'
    $record.ready_file = Join-Path $EvidenceDirectory 'outside.json'; Save-Json $record $recordPath
    Assert-Throws { Get-PrismLiveService $private $workspace 'fixture' } 'Ready path outside private state was accepted.'
    $record.ready_file = $readyPath; Save-Json $record $recordPath
    $ready.service_id = 'wrong'; Save-Json $ready $readyPath
    Assert-Throws { Get-PrismLiveService $private $workspace 'fixture' } 'Mismatched boot was accepted.'
    $ready.service_id = 'service-fixture'
    foreach ($url in @('http://localhost:3847/', 'https://127.0.0.1/', 'http://127.0.0.1/?other=1', 'http://127.0.0.1/path', 'http://user@127.0.0.1/')) {
        $ready.url = $url + '#token=' + $token; Save-Json $ready $readyPath
        Assert-Throws { Get-PrismReadyConnection $readyPath $workspace 'fixture' 'service-fixture' } 'Unsafe local connection URL was accepted.'
    }
    $passed.Add('publication_scope_boot_and_loopback_identity')
} finally { $http.Dispose() }

foreach ($mode in @('mismatch', 'stopping', 'unknown')) {
    $status = $service.Clone()
    if ($mode -eq 'mismatch') { $status.service_id = 'another-boot' } else { $status.phase = $mode }
    $http = [PrismLab.Launcher.Tests.LocalHttp]::new(($status | ConvertTo-Json -Compress))
    try {
        $ready.url = "http://127.0.0.1:$($http.Port)/#token=$token"; Save-Json $ready $readyPath
        if ($mode -eq 'stopping') {
            Assert-True ((Get-PrismLiveService $private $workspace 'fixture').Phase -eq 'stopping') 'A stopping service lost its recovery connection.'
        }
        else { Assert-Throws { Get-PrismLiveService $private $workspace 'fixture' } "A $mode service was reused." }
    } finally { $http.Dispose() }
}
$redirectTarget = [PrismLab.Launcher.Tests.LocalHttp]::new('{}')
$redirect = [PrismLab.Launcher.Tests.LocalHttp]::new('{}', 302, "http://127.0.0.1:$($redirectTarget.Port)/")
try {
    $ready.url = "http://127.0.0.1:$($redirect.Port)/#token=$token"; Save-Json $ready $readyPath
    Assert-True ($null -eq (Get-PrismLiveService $private $workspace 'fixture')) 'Redirect was accepted as a service.'
    Assert-True ($redirectTarget.Requests -eq 0) 'Authenticated service request followed a redirect.'
} finally { $redirect.Dispose(); $redirectTarget.Dispose() }
$passed.Add('changed_boot_and_redirect_rejected_stopping_is_recovery_only')

$sentinel = '中文 environment with spaces ; "quoted" = % &'
$previous = [Environment]::GetEnvironmentVariable('PRISMLAB_LAUNCHER_TEST_SENTINEL', 'Process')
try {
    [Environment]::SetEnvironmentVariable('PRISMLAB_LAUNCHER_TEST_SENTINEL', $sentinel, 'Process')
    $output = Join-Path $workspace 'echo output.json'
    $extra = @('中文 & value', 'embedded"quote', 'trailing\', 'a;b|c%PATH%')
    $nativePid = Start-PrismBackgroundProcess (Get-Command pwsh -CommandType Application).Source (@('-NoProfile', '-File', (Join-Path $PSScriptRoot 'launcher-echo.ps1'), $output) + $extra) $workspace
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while (-not (Test-Path -LiteralPath $output) -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 50 }
    Assert-True (Test-Path -LiteralPath $output) 'The WMI echo fixture did not complete.'
    $echo = Read-PrismJsonFile $output
    Assert-True ($echo.sentinel -ceq $sentinel) 'Process environment was not preserved by WMI startup.'
    Assert-True (Test-PrismSamePath $echo.working_directory $workspace) 'Working directory changed during WMI startup.'
    Assert-True ($echo.arguments.Count -eq $extra.Count) 'WMI argument count changed.'
    for ($index = 0; $index -lt $extra.Count; $index++) { Assert-True ($echo.arguments[$index] -ceq $extra[$index]) "WMI argument $index changed." }
    $passed.Add('real_wmi_environment_unicode_quoted_arguments')
} finally { [Environment]::SetEnvironmentVariable('PRISMLAB_LAUNCHER_TEST_SENTINEL', $previous, 'Process') }

function Invoke-CimMethod { param($ClassName, $MethodName, $Arguments, $ErrorAction) return [pscustomobject]@{ ReturnValue = 2; ProcessId = 0 } }
try { Assert-Throws { Start-PrismBackgroundProcess 'C:\fixture.exe' @() $workspace } 'WMI denial was ignored.' }
finally { Remove-Item Function:\Invoke-CimMethod }
$passed.Add('wmi_failure_has_no_alternate_launch')
Save-Json @{ passed = $passed.ToArray(); count = $passed.Count; native_model_calls = 0; completed_at = [DateTimeOffset]::Now.ToString('o') } (Join-Path $EvidenceDirectory 'result.json')
Write-Host "Launcher primitive fixtures passed: $($passed.Count). Evidence: $EvidenceDirectory"
