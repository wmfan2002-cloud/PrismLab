# Shared launcher primitives. This file has no startup side effects.

function ConvertTo-PrismWindowsArgument {
    param([AllowEmptyString()][Parameter(Mandatory)][string]$Value)
    if ($Value.Contains([char]0)) { throw 'A native argument contains an invalid null character.' }
    $result = [Text.StringBuilder]::new()
    [void]$result.Append('"')
    $slashes = 0
    foreach ($character in $Value.ToCharArray()) {
        if ($character -eq '\') { $slashes++; continue }
        if ($character -eq '"') { [void]$result.Append(('\' * (2 * $slashes + 1))) }
        else { [void]$result.Append(('\' * $slashes)) }
        $slashes = 0
        [void]$result.Append($character)
    }
    [void]$result.Append(('\' * (2 * $slashes)))
    [void]$result.Append('"')
    return $result.ToString()
}

function Join-PrismWindowsCommandLine {
    param([AllowEmptyString()][Parameter(Mandatory)][string[]]$Arguments)
    $line = ($Arguments | ForEach-Object { ConvertTo-PrismWindowsArgument -Value $_ }) -join ' '
    if ($line.Length -ge 32767) { throw 'The native command line exceeds the Windows length limit.' }
    return $line
}

function Get-PrismPathIdentity {
    param([Parameter(Mandatory)][string]$Path)
    if ($Path.StartsWith('\\?\UNC\', [StringComparison]::OrdinalIgnoreCase)) { $Path = '\\' + $Path.Substring(8) }
    elseif ($Path.StartsWith('\\?\', [StringComparison]::OrdinalIgnoreCase)) { $Path = $Path.Substring(4) }
    if (-not [IO.Path]::IsPathFullyQualified($Path)) { throw 'A service publication contains a relative path.' }
    $full = [IO.Path]::GetFullPath($Path)
    $root = [IO.Path]::GetPathRoot($full)
    if ($full.Length -gt $root.Length) { $full = $full.TrimEnd([char[]]@('\', '/')) }
    return $full
}

function Test-PrismSamePath {
    param([string]$Left, [string]$Right)
    $comparison = if ($IsWindows) { [StringComparison]::OrdinalIgnoreCase } else { [StringComparison]::Ordinal }
    return [string]::Equals((Get-PrismPathIdentity $Left), (Get-PrismPathIdentity $Right), $comparison)
}

function Read-PrismJsonFile {
    param([Parameter(Mandatory)][string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    $file = Get-Item -LiteralPath $Path -Force
    if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $file.Length -gt 65536) {
        throw 'The private service publication is not a supported regular file.'
    }
    try { return Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json -AsHashtable }
    catch { throw 'The private service publication is incomplete or invalid JSON.' }
}

function Get-PrismReadyConnection {
    param([string]$ReadyFile, [string]$Workspace, [string]$Project, [string]$ServiceId)
    $ready = Read-PrismJsonFile $ReadyFile
    if ($null -eq $ready) { return $null }
    if ($ready -isnot [System.Collections.IDictionary] -or
        $ready['service_id'] -isnot [string] -or $ready['service_id'] -notmatch '^[a-zA-Z0-9][a-zA-Z0-9_-]{0,127}$' -or
        $ready['project_id'] -cne $Project -or $ready['workspace'] -isnot [string] -or
        -not (Test-PrismSamePath $ready['workspace'] $Workspace) -or
        ($ServiceId -and $ready['service_id'] -cne $ServiceId)) {
        throw 'The private connection file does not match this service and workspace.'
    }
    $url = $null
    if ($ready['url'] -isnot [string] -or -not [Uri]::TryCreate($ready['url'], [UriKind]::Absolute, [ref]$url) -or
        $url.Scheme -cne 'http' -or $url.Host -cne '127.0.0.1' -or $url.UserInfo -or
        $url.Port -lt 1 -or $url.AbsolutePath -cne '/' -or $url.Query -or $url.Fragment -cnotmatch '^#token=[a-f0-9]{64}$') {
        throw 'The server returned an invalid local launch address.'
    }
    # Internal only: never emit Url/Token to a console or diagnostic file.
    return @{
        Url = $ready['url']; Authority = $url.GetLeftPart([UriPartial]::Authority)
        Token = $url.Fragment.Substring(7); ServiceId = $ready['service_id']; ReadyFile = $ReadyFile
    }
}

function Get-PrismServiceStatus {
    param([Parameter(Mandatory)][hashtable]$Connection, [string]$Workspace, [string]$Project)
    $handler = [Net.Http.HttpClientHandler]::new()
    $handler.AllowAutoRedirect = $false
    $handler.UseProxy = $false
    $client = [Net.Http.HttpClient]::new($handler)
    $client.Timeout = [TimeSpan]::FromSeconds(3)
    $request = [Net.Http.HttpRequestMessage]::new([Net.Http.HttpMethod]::Get, "$($Connection.Authority)/api/v1/service")
    $request.Headers.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer', $Connection.Token)
    $response = $null
    try {
        try { $response = $client.SendAsync($request).GetAwaiter().GetResult() }
        catch { return $null } # A new process must still acquire WorkspaceLease.
        if (-not $response.IsSuccessStatusCode) { return $null }
        try { $status = $response.Content.ReadAsStringAsync().GetAwaiter().GetResult() | ConvertFrom-Json -AsHashtable }
        catch { throw 'The local endpoint returned invalid service identity data.' }
        if ($status -isnot [System.Collections.IDictionary] -or $status['service_id'] -cne $Connection.ServiceId -or
            $status['project_id'] -cne $Project -or $status['workspace'] -isnot [string] -or
            -not (Test-PrismSamePath $status['workspace'] $Workspace)) {
            throw 'The local endpoint belongs to a different service or workspace; it was not reused.'
        }
        if ($status['phase'] -cnotin @('running', 'stopping', 'ready_to_exit', 'needs_attention', 'exiting')) {
            throw 'The matching service returned an unsupported lifecycle phase.'
        }
        return $status
    }
    finally {
        if ($response) { $response.Dispose() }
        $request.Dispose()
        $client.Dispose()
    }
}

function Get-PrismLiveService {
    param([string]$PrivateState, [string]$Workspace, [string]$Project)
    $record = Read-PrismJsonFile (Join-Path $PrivateState 'web-service.json')
    if ($null -eq $record) { return $null }
    if ($record -isnot [System.Collections.IDictionary] -or
        ($record['schema_version'] -isnot [long] -and $record['schema_version'] -isnot [int]) -or $record['schema_version'] -ne 1 -or
        $record['service_id'] -isnot [string] -or $record['project_id'] -isnot [string] -or
        $record['workspace'] -isnot [string] -or
        $record['ready_file'] -isnot [string]) {
        throw 'The private service record does not match this workspace and project.'
    }
    if ($record['project_id'] -cne $Project) {
        throw '此启动记录属于另一个 Project。请使用匹配的 Project 和私有目录后重试。'
    }
    if (-not (Test-PrismSamePath $record['workspace'] $Workspace)) {
        throw '此启动记录属于另一个工作区。请返回原工作区，或将此副本作为新 Project 创建。'
    }
    $readyPath = Get-PrismPathIdentity $record['ready_file']
    $privatePath = (Get-PrismPathIdentity $PrivateState).TrimEnd([char[]]@('\', '/')) + [IO.Path]::DirectorySeparatorChar
    $comparison = if ($IsWindows) { [StringComparison]::OrdinalIgnoreCase } else { [StringComparison]::Ordinal }
    if (-not $readyPath.StartsWith($privatePath, $comparison)) {
        throw 'The service connection file is outside its private state directory.'
    }
    $connection = Get-PrismReadyConnection $readyPath $Workspace $Project $record['service_id']
    if ($null -eq $connection) { return $null }
    $status = Get-PrismServiceStatus $connection $Workspace $Project
    if ($null -eq $status) { return $null }
    $connection.Phase = $status.phase
    return $connection
}

function Get-PrismStartupFailure {
    param([string]$PrivateState, [string]$Workspace, [string]$Project, [string]$ReadyFile)
    # The ready filename identifies this one launch. Never search for a newest
    # receipt or trust a path named by an unverified file.
    try {
        $readyPath = Get-PrismPathIdentity $ReadyFile
        $privatePath = Get-PrismPathIdentity $PrivateState
        $prefix = $privatePath.TrimEnd([char[]]@('\', '/')) + [IO.Path]::DirectorySeparatorChar
        $comparison = if ($IsWindows) { [StringComparison]::OrdinalIgnoreCase } else { [StringComparison]::Ordinal }
        if (-not $readyPath.StartsWith($prefix, $comparison)) { return $null }
        $receiptPath = $readyPath + '.startup-error.json'
        if (-not (Test-Path -LiteralPath $receiptPath)) { return $null }
        $file = Get-Item -LiteralPath $receiptPath -Force
        if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $file.Length -gt 16384) { return $null }
        $parent = $file.Directory
        while ($parent -and $parent.FullName.Length -ge $privatePath.Length) {
            if ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $null }
            if (Test-PrismSamePath $parent.FullName $privatePath) { break }
            $parent = $parent.Parent
        }
        $stream = [IO.File]::Open($receiptPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
        try {
            $buffer = [byte[]]::new(16385)
            $length = 0
            while ($length -lt $buffer.Length) {
                $read = $stream.Read($buffer, $length, $buffer.Length - $length)
                if ($read -eq 0) { break }
                $length += $read
            }
            if ($length -gt 16384) { return $null }
            $text = [Text.UTF8Encoding]::new($false, $true).GetString($buffer, 0, $length)
        } finally { $stream.Dispose() }
        $receipt = $text | ConvertFrom-Json -AsHashtable
        if ($receipt -isnot [System.Collections.IDictionary] -or $receipt['schema_version'] -ne 1 -or
            $receipt['project_id'] -cne $Project -or $receipt['workspace'] -isnot [string] -or
            -not (Test-PrismSamePath $receipt['workspace'] $Workspace) -or
            $receipt['ready_file'] -isnot [string] -or -not (Test-PrismSamePath $receipt['ready_file'] $readyPath) -or
            $receipt['error'] -isnot [System.Collections.IDictionary]) { return $null }
        $failure = $receipt['error']
        if ($failure['code'] -isnot [string] -or $failure['code'] -cnotmatch '^[a-z][a-z0-9_]{0,63}$' -or
            $failure['message'] -isnot [string] -or [string]::IsNullOrWhiteSpace($failure['message']) -or
            $failure['message'] -match '[\x00-\x1f\x7f]') { return $null }
        return "[$($failure['code'])]: $($failure['message'])"
    }
    catch { return $null } # A partial/invalid receipt is not a diagnosis.
}

function Get-PrismLaunchObservation {
    param([string]$PrivateState, [string]$Workspace, [string]$Project, [string]$ReadyFile)
    # A matching winning service takes precedence over this candidate's failed
    # attempt, even when the candidate exited before its PID could be opened.
    $connection = Get-PrismLiveService $PrivateState $Workspace $Project
    if ($connection) { return @{ Connection = $connection; Failure = $null } }
    return @{ Connection = $null; Failure = (Get-PrismStartupFailure $PrivateState $Workspace $Project $ReadyFile) }
}

function Get-PrismUnconfirmedLaunchMessage {
    param([AllowNull()][string]$Detail)
    if ($Detail) { return "Web service did not start. $Detail" }
    return '未确认 Web 服务启动，且未取得本次启动诊断。请去掉 -Background，以相同工作区、Project 和私有目录前台重试，查看具体错误；未强制停止后台进程。'
}

function Start-PrismBackgroundProcess {
    param([string]$Executable, [string[]]$Arguments, [string]$WorkingDirectory)
    if (-not $IsWindows) { throw '-Background currently requires Windows; foreground startup remains available.' }
    $environment = [Collections.Generic.List[string]]::new()
    foreach ($entry in [Environment]::GetEnvironmentVariables('Process').GetEnumerator()) {
        $environment.Add("$($entry.Key)=$($entry.Value)")
    }
    $startup = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{
        ShowWindow = [uint16]0
        # WMI's explicit environment block is Unicode, including non-ASCII
        # Windows/user values. This flag is required, not a Job-escape claim.
        CreateFlags = [uint32]0x08000400 # CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT
        EnvironmentVariables = $environment.ToArray()
    }
    try {
        $created = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{
            CommandLine = Join-PrismWindowsCommandLine (@($Executable) + $Arguments)
            CurrentDirectory = $WorkingDirectory
            ProcessStartupInformation = $startup
        } -ErrorAction Stop
    }
    catch { throw 'Windows could not create the background service through WMI. No alternate launch mode was attempted.' }
    finally { $environment.Clear(); $startup = $null }
    if ($created.ReturnValue -ne 0 -or $created.ProcessId -eq 0) {
        throw "Windows rejected background service creation (WMI result $($created.ReturnValue))."
    }
    return [int]$created.ProcessId
}

function Enter-PrismBuildLock {
    param([string]$Path)
    $stream = [IO.File]::Open($Path, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::ReadWrite)
    $waiting = $false
    try {
        while ($true) {
            try { $stream.Lock(0, 1); return $stream }
            catch [IO.IOException] {
                if (-not $waiting) { Write-Host 'Waiting for another PrismLab launcher to finish building/copying.'; $waiting = $true }
                Start-Sleep -Milliseconds 200
            }
        }
    }
    catch { $stream.Dispose(); throw }
}
