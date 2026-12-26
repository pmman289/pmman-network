# Common helpers for the disposable Windows guest. Importing this module must
# not read fixtures, start a process, change the network, or contact a server.
$ErrorActionPreference = 'Stop'

function Assert-PmmanAcceptanceGuest {
    if ($env:OS -ne 'Windows_NT' -or ![Environment]::Is64BitProcess) {
        throw 'Run with 64-bit Windows PowerShell in the broker guest.'
    }
    $system = Get-CimInstance -ClassName Win32_ComputerSystem
    $user = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if ($system.Manufacturer -ne 'Microsoft Corporation' -or $system.Model -ne 'Virtual Machine' -or
        !(Test-Path -LiteralPath (Join-Path $env:ProgramData 'CodexHarness') -PathType Container) -or
        !$user.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'An elevated disposable Hyper-V broker guest is required. Host execution is disabled.'
    }
    if ((Get-Process -Name pmman-client,pmman-network-service,pmman-network-updater* -ErrorAction SilentlyContinue) -or
        (Get-Service -Name 'WireGuardTunnel$pmman*' -ErrorAction SilentlyContinue)) {
        throw 'The guest already has a Pmman process or tunnel. Refusing to reuse or stop it.'
    }
}

function Assert-PmmanPublicHost {
    param([string]$Name)
    $ip = $null
    if ([Net.IPAddress]::TryParse($Name, [ref]$ip)) {
        if ($ip.IsIPv4MappedToIPv6) { $ip = $ip.MapToIPv4() }
        $octets = $ip.GetAddressBytes()
        if ($octets.Length -eq 4) {
            if ($octets[0] -in @(0,10,127) -or $octets[0] -ge 224 -or
                ($octets[0] -eq 100 -and $octets[1] -in 64..127) -or
                ($octets[0] -eq 169 -and $octets[1] -eq 254) -or
                ($octets[0] -eq 172 -and $octets[1] -in 16..31) -or
                ($octets[0] -eq 192 -and $octets[1] -eq 168)) { throw 'Expected a public IP.' }
        } elseif (($octets[0] -band 0xe0) -ne 0x20) { throw 'Expected a global unicast IP.' }
        return
    }
    $name = $Name.TrimEnd('.')
    if ($name.Length -gt 253 -or !$name.Contains('.') -or $name -match '(^|\.)(localhost|local)$' -or
        $name -match '^[0-9.]+$' -or [Uri]::CheckHostName($name) -ne 'Dns') {
        throw 'Expected a public DNS hostname.'
    }
}

function Get-PmmanPublicBase {
    param([string]$Value)
    # Reject ambiguous authority, userinfo, redirects to local labs, escaped
    # paths and dot segments before Uri can normalize them away.
    if ($Value.Length -gt 2048 -or $Value -cnotmatch '\Ahttps://(?:[a-zA-Z0-9.-]+|\[[0-9a-fA-F:]+\])(?::[1-9][0-9]{0,4})?(?:/[a-zA-Z0-9._~-]+)*/?\z' -or
        $Value -match '/\.\.?(?:/|$)') { throw 'Invalid public master URL.' }
    $uri = [Uri]$Value
    if (!$uri.IsAbsoluteUri -or $uri.IsLoopback -or $uri.HostNameType -eq 'Basic' -or $uri.Port -le 0) {
        throw 'A public HTTPS master is required.'
    }
    Assert-PmmanPublicHost $uri.DnsSafeHost
    return $Value.TrimEnd('/')
}

function Assert-PmmanTestProfile {
    param($Deployment, $Credentials)
    if ($Deployment.profile -isnot [string] -or $Credentials.profile -isnot [string] -or
        $Deployment.profile -cnotin @('test','acceptance') -or
        $Credentials.profile -cne $Deployment.profile -or
        $Deployment.master -isnot [string] -or $Credentials.master -isnot [string]) {
        throw 'Use dedicated, explicitly matched test deployment and credential files.'
    }
    $master = Get-PmmanPublicBase $Deployment.master
    if (([Uri]$master).DnsSafeHost.TrimEnd('.') -in @('network.pmman.tech','1.14.226.49') -or
        (Get-PmmanPublicBase $Credentials.master) -cne $master) {
        throw 'Public tests must not use a production master or mismatched credentials.'
    }
    return $master
}

function Get-PmmanRequestKind {
    param([string]$Path, [bool]$Bearer, [bool]$Credentials, [bool]$Installer, [bool]$RateChange = $false)
    $isRate = $Path -cmatch '\A/v1/admin/nodes/(?!legacy\z)[a-zA-Z0-9_-]{1,64}\z'
    $isAdmin = $isRate -or ($Path -cmatch '\A/v1/(admin/nodes|admin/devices(?:/[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}/revoke)?|auth/logout)\z')
    $isLogin = $Path -ceq '/v1/auth/login'
    $isRelease = $Path -cmatch '\A/v1/client/releases/(stable|beta)/latest\?platform=windows&arch=x64\z'
    $isPackage = $Path -cmatch '\A/v1/client/releases/(stable|beta)/[0-9][0-9a-zA-Z.+-]*/download\z'
    if (!($isAdmin -or $isLogin -or $isRelease -or $isPackage) -or $isAdmin -ne $Bearer -or
        $isLogin -ne $Credentials -or $isPackage -ne $Installer -or $isRate -ne $RateChange) {
        throw 'Unexpected master request or credential scope.'
    }
    if ($isLogin) { return 'login' }
    if ($isRelease) { return 'manifest' }
    if ($isPackage) { return 'installer' }
    if ($Path -ceq '/v1/admin/devices') { return 'devices' }
    if ($Path -ceq '/v1/admin/nodes') { return 'nodes' }
    if ($isRate) { return 'rate' }
    if ($Path -ceq '/v1/auth/logout') { return 'logout' }
    return 'revoke'
}

function Get-PmmanRatePayload {
    param([hashtable]$Limit)
    if ($Limit.Count -ne 2) { throw 'Only upload and download limits are accepted.' }
    foreach ($key in @('uploadMbps','downloadMbps')) {
        if (!$Limit.ContainsKey($key) -or ($Limit[$key] -isnot [int] -and $Limit[$key] -isnot [long]) -or
            $Limit[$key] -lt 0 -or $Limit[$key] -gt 100000) {
            throw 'Invalid test node bandwidth.'
        }
    }
    return @{ enabled = $true; rate_limit = @{
        uploadMbps = [int]$Limit.uploadMbps; downloadMbps = [int]$Limit.downloadMbps
    }}
}

function Get-PmmanExpectedHeaders {
    param([string]$Kind, [string]$Path, $ExpectedDevice, [hashtable]$ExpectedRate)
    # Require a compare-and-set on every test mutation. Never send either
    # precondition to a login, logout, list or release endpoint.
    if (($Kind -ceq 'revoke') -ne ($null -ne $ExpectedDevice) -or
        ($Kind -ceq 'rate') -ne ($null -ne $ExpectedRate)) {
        throw 'Missing or misplaced acceptance precondition.'
    }
    if ($Kind -ceq 'revoke') {
        $version = $ExpectedDevice.config_version
        $key = $ExpectedDevice.public_key
        # Match the master's 32-byte canonical WireGuard key format.
        if (($ExpectedDevice -isnot [hashtable] -and $ExpectedDevice -isnot [Management.Automation.PSCustomObject]) -or
            $ExpectedDevice.device_id -isnot [string] -or
            !$Path.Equals("/v1/admin/devices/$($ExpectedDevice.device_id)/revoke", [StringComparison]::Ordinal) -or
            ($version -isnot [int] -and $version -isnot [long] -and $version -isnot [uint64]) -or $version -lt 1 -or
            $key -isnot [string] -or $key -cnotmatch '\A(?!A{43}=)[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=\z') {
            throw 'Invalid expected test device generation.'
        }
        return @{ 'x-pmman-expected-device-generation' = "$($version):$key" }
    }
    if ($Kind -ceq 'rate') {
        $limit = (Get-PmmanRatePayload $ExpectedRate).rate_limit
        return @{ 'x-pmman-expected-node-rate' = "$($limit.uploadMbps):$($limit.downloadMbps)" }
    }
    return @{}
}

function Assert-PmmanMasterStatus {
    param([string]$Kind, [int]$Status)
    if ($Status -eq 412 -and $Kind -in @('rate','revoke')) {
        # A rejected precondition proves this request never committed.
        $conflict = [InvalidOperationException]::new('The test resource changed before the operation.')
        $conflict.Data['PmmanPreconditionFailed'] = $true
        throw $conflict
    }
    $expected = if ($Kind -in @('revoke','logout')) { 204 } else { 200 }
    if ($Status -ne $expected) { throw 'Unexpected master HTTP status.' }
}

function Invoke-PmmanMaster {
    param([string]$Base, [string]$Path, [string]$Token, [hashtable]$Login, [switch]$Installer,
        [hashtable]$NodeRate, $ExpectedDevice, [hashtable]$ExpectedRate)
    $base = Get-PmmanPublicBase $Base
    $kind = Get-PmmanRequestKind $Path ([bool]$Token) ($null -ne $Login) ([bool]$Installer) ($null -ne $NodeRate)
    $headers = Get-PmmanExpectedHeaders $kind $Path $ExpectedDevice $ExpectedRate
    if ($Token -or $Login) {
        if (([Uri]$base).DnsSafeHost.TrimEnd('.') -in @('network.pmman.tech','1.14.226.49')) {
            throw 'Production credentials are forbidden in acceptance.'
        }
    }
    Add-Type -AssemblyName System.Net.Http
    $handler = [Net.Http.HttpClientHandler]::new()
    $handler.AllowAutoRedirect = $false
    $handler.UseCookies = $false
    $handler.UseProxy = $false
    $client = [Net.Http.HttpClient]::new($handler)
    $response = $null
    $content = $null
    try {
        $client.Timeout = [TimeSpan]::FromSeconds($(if ($Installer) { 300 } else { 20 }))
        $client.MaxResponseContentBufferSize = if ($Installer) { 64MB } elseif ($kind -in @('devices','nodes','rate')) { 8MB } else { 256KB }
        if ($Token) {
            $client.DefaultRequestHeaders.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer', $Token)
        }
        foreach ($name in $headers.Keys) { $client.DefaultRequestHeaders.Add($name, $headers[$name]) }
        if ($kind -in @('login','rate')) {
            $payload = if ($kind -eq 'rate') { Get-PmmanRatePayload $NodeRate } else { $Login }
            $content = [Net.Http.StringContent]::new(($payload | ConvertTo-Json -Compress -Depth 4), [Text.Encoding]::UTF8, 'application/json')
        }
        if ($kind -in @('login','rate','revoke','logout')) { $response = $client.PostAsync("$base$Path", $content).GetAwaiter().GetResult() }
        else { $response = $client.GetAsync("$base$Path").GetAwaiter().GetResult() }
        Assert-PmmanMasterStatus $kind ([int]$response.StatusCode)
        if ($kind -in @('revoke','logout')) { return }
        $bytes = $response.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult()
        if ($Installer) {
            $sha = [Security.Cryptography.SHA256]::Create()
            try {
                return [pscustomobject]@{
                    Size = $bytes.LongLength
                    Sha256 = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '').ToLowerInvariant()
                }
            } finally { $sha.Dispose() }
        }
        $json = [Text.UTF8Encoding]::new($false, $true).GetString($bytes)
        if ($kind -in @('devices','nodes') -and !$json.TrimStart().StartsWith('[')) {
            throw 'Missing master list. Refusing to treat this response as an empty test environment.'
        }
        return ($json | ConvertFrom-Json)
    } finally {
        if ($response) { $response.Dispose() }
        if ($content) { $content.Dispose() }
        $client.Dispose()
    }
}

function Start-PmmanAcceptanceService {
    param([string]$Path, [string]$Master, [string]$Tunnel)
    $file = Get-Item -LiteralPath $Path
    if ($file.Name -ine 'pmman-network-service.exe' -or $file -isnot [IO.FileInfo] -or
        ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Expected the packaged service.' }
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $file.FullName
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $profile = Join-Path $env:LOCALAPPDATA ('PmmanAcceptance\' + [Guid]::NewGuid().ToString('N'))
    $info.EnvironmentVariables['LOCALAPPDATA'] = $profile
    $info.EnvironmentVariables['PMMAN_AUTH_STATE_PATH'] = Join-Path $profile 'login.json'
    $info.EnvironmentVariables['PMMAN_CONTROL_PLANE'] = Get-PmmanPublicBase $Master
    $info.EnvironmentVariables['PMMAN_UI_PARENT_PID'] = [string]$PID
    $info.EnvironmentVariables['PMMAN_WG_TUNNEL_NAME'] = $Tunnel
    $child = [Diagnostics.Process]::Start($info)
    $null = Wait-PmmanServiceReady $child -TimeoutSeconds 35
    return $child
}

function Wait-PmmanReadyStatus {
    param([scriptblock]$ReadStatus, [string]$Version, [int]$TimeoutSeconds)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $status = & $ReadStatus
        if ($status.state -isnot [string] -or $status.authRestorePending -isnot [bool] -or
            $status.authenticated -isnot [bool] -or $status.authenticated -or
            $status.cleanupPending -isnot [bool] -or $status.cleanupPending -or $status.connectionWaitingCleanup -or
            $status.serviceUnavailable -or $null -ne $status.tunnelMode -or $null -ne $status.deviceId -or
            $null -ne $status.userId -or $null -ne $status.username -or $null -ne $status.role -or
            ($Version -and ($status.clientUpdate.currentVersion -isnot [string] -or
                $status.clientUpdate.currentVersion -cne $Version))) {
            throw 'Expected a clean matching service.'
        }
        if (!$status.authRestorePending -and $status.state -ceq 'disconnected') { return $status }
        if ($timer.Elapsed.TotalSeconds -ge $TimeoutSeconds) { break }
        Start-Sleep -Milliseconds 250
    } while ($timer.Elapsed.TotalSeconds -lt $TimeoutSeconds)
    throw 'The isolated service did not finish startup.'
}

function Wait-PmmanServiceReady {
    param([Diagnostics.Process]$Service, [string]$Version, [int]$TimeoutSeconds = 45)
    return Wait-PmmanReadyStatus { Invoke-PmmanAcceptanceIpc $Service @{ action = 'status' } } $Version $TimeoutSeconds
}

function Invoke-PmmanAcceptanceIpc {
    param([Diagnostics.Process]$Service, [hashtable]$Request)
    return Invoke-PmmanIpcCommand { Invoke-PmmanPipeExchange $Service $Request }
}

function Invoke-PmmanIpcCommand {
    param([scriptblock]$Exchange)
    # Only a command-gate refusal proves a mutation has not started. Any
    # transport error, invalid reply or other failure escapes immediately.
    $elapsed = [Diagnostics.Stopwatch]::StartNew()
    $maxAttempts = 6
    for ($attempt = 1; $attempt -le $maxAttempts; $attempt++) {
        $json = & $Exchange
        if ($json -isnot [string] -or !$json.TrimStart().StartsWith('{')) { throw 'Invalid IPC reply.' }
        $response = $json | ConvertFrom-Json
        if ($response.ok -isnot [bool] -or $response.status -isnot [Management.Automation.PSCustomObject]) {
            throw 'Invalid IPC reply.'
        }
        $busy = $response.status.commandBusy
        if ($response.ok) {
            if ($busy) { throw 'Conflicting IPC reply.' }
            return $response.status
        }
        # PowerShell property access alone is case insensitive.
        if ($busy -isnot [bool] -or !$busy -or $response.PSObject.Properties['ok'].Name -cne 'ok' -or
            $response.PSObject.Properties['status'].Name -cne 'status' -or
            $response.status.PSObject.Properties['commandBusy'].Name -cne 'commandBusy') {
            throw 'IPC request failed.'
        }
        $delay = 200 * $attempt
        if ($attempt -eq $maxAttempts -or $elapsed.ElapsedMilliseconds + $delay -ge 5000) { break }
        Start-Sleep -Milliseconds $delay
    }
    throw 'The service command gate remained busy.'
}

function Invoke-PmmanPipeExchange {
    param([Diagnostics.Process]$Service, [hashtable]$Request)
    if (!$Service -or $Service.HasExited) { throw 'The test service is unavailable.' }
    if (!('PmmanAcceptance.Pipe' -as [type])) {
        $references = @{}
        if ($PSVersionTable.PSEdition -eq 'Desktop') { $references.ReferencedAssemblies = @('System.Core.dll') }
        Add-Type -Namespace PmmanAcceptance -Name Pipe @references -MemberDefinition @'
        [System.Runtime.InteropServices.DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool GetNamedPipeServerProcessId(
            Microsoft.Win32.SafeHandles.SafePipeHandle pipe, out uint processId);
'@
    }
    $timeout = switch ($Request.action) {
        'connect' { 240000 }
        'status' { 10000 }
        'check_update' { 15000 }
        'download_update' { 15000 }
        default { 90000 }
    }
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', 'pmman-network', [IO.Pipes.PipeDirection]::InOut, [IO.Pipes.PipeOptions]::Asynchronous)
    $body = [IO.MemoryStream]::new()
    try {
        $pipe.Connect(15000)
        [uint32]$owner = 0
        if (![PmmanAcceptance.Pipe]::GetNamedPipeServerProcessId($pipe.SafePipeHandle, [ref]$owner) -or
            $owner -ne $Service.Id -or $Service.HasExited) { throw 'Unexpected IPC service identity.' }
        $utf8 = [Text.UTF8Encoding]::new($false, $true)
        $bytes = $utf8.GetBytes(($Request | ConvertTo-Json -Compress) + [char]10)
        if ($bytes.Length -gt 64KB -or !$pipe.WriteAsync($bytes, 0, $bytes.Length).Wait(5000)) {
            throw 'IPC write failed.'
        }
        $elapsed = [Diagnostics.Stopwatch]::StartNew()
        $buffer = [byte[]]::new(8192)
        do {
            $remaining = $timeout - $elapsed.ElapsedMilliseconds
            if ($remaining -le 0) { throw 'IPC read timed out.' }
            $read = $pipe.ReadAsync($buffer, 0, $buffer.Length)
            if (!$read.Wait([int]$remaining) -or !$read.Result -or $body.Length + $read.Result -gt 8MB) {
                throw 'Incomplete or oversized IPC reply.'
            }
            $body.Write($buffer, 0, $read.Result)
        } until ($buffer[$read.Result - 1] -eq 10)
        return $utf8.GetString($body.ToArray())
    } finally {
        $pipe.Dispose()
        $body.Dispose()
    }
}

function Stop-PmmanAcceptanceProcess {
    param([Diagnostics.Process]$Process)
    if (!$Process) { return }
    # Use the process handle returned at launch or explicitly verified against
    # the unique install path and parent. Never signal by image name or PID.
    try {
        if (!$Process.HasExited) {
            try { $Process.Kill() } catch { if (!$Process.HasExited) { throw } }
            if (!$Process.WaitForExit(10000)) { throw 'A test process did not exit.' }
        }
    } finally { $Process.Dispose() }
}

function ConvertTo-PmmanReleaseVersion {
    param([string]$Value)
    $number = '(?:0|[1-9][0-9]*)'
    $identifier = "(?:$number|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
    $semver = "\A($number\.$number\.$number)(?:-($identifier(?:\.$identifier)*))?(?:\+[0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*)?\z"
    if ($Value.Length -gt 120 -or $Value -cnotmatch $semver) { throw 'Invalid release version.' }
    # Match Rust semver's u64 core components. Build metadata does not
    # participate in cmp_precedence, including for prerelease builds.
    return @{
        Core = [uint64[]]$Matches[1].Split('.')
        Pre = @(if ($Matches[2]) { $Matches[2].Split('.') })
    }
}

function Test-PmmanUpgrade {
    param([string]$Installed, [string]$Target)
    $old = ConvertTo-PmmanReleaseVersion $Installed
    $new = ConvertTo-PmmanReleaseVersion $Target
    for ($i = 0; $i -lt 3; $i++) {
        if ($old.Core[$i] -ne $new.Core[$i]) { return $old.Core[$i] -lt $new.Core[$i] }
    }
    if (!$old.Pre.Count -or !$new.Pre.Count) { return $old.Pre.Count -gt 0 }
    for ($i = 0; $i -lt [Math]::Min($old.Pre.Count, $new.Pre.Count); $i++) {
        $left = $old.Pre[$i]
        $right = $new.Pre[$i]
        $comparison = [string]::CompareOrdinal($left, $right)
        if (!$comparison) { continue }
        $numericLeft = $left -cmatch '\A[0-9]+\z'
        $numericRight = $right -cmatch '\A[0-9]+\z'
        if ($numericLeft -ne $numericRight) { return $numericLeft }
        # Numeric prerelease identifiers have no fixed integer size.
        if ($numericLeft -and $left.Length -ne $right.Length) { return $left.Length -lt $right.Length }
        return $comparison -lt 0
    }
    return $old.Pre.Count -lt $new.Pre.Count
}

function Get-PmmanReleaseIdentity {
    param($Manifest, [string]$Version, [string]$Channel)
    $target = $Manifest.version
    $null = ConvertTo-PmmanReleaseVersion $target
    if ($target -isnot [string] -or
        ($Version -and $target -cne $Version) -or ($Channel -and $Manifest.channel -cne $Channel) -or
        $Manifest.channel -cnotin @('stable','beta') -or $Manifest.product -cne 'pmman-network-client' -or
        $Manifest.platform -cne 'windows' -or $Manifest.arch -cne 'x64' -or
        $Manifest.sha256 -cnotmatch '\A[0-9a-fA-F]{64}\z' -or $Manifest.signature -cnotmatch '\A[A-Za-z0-9+/]{86}==\z' -or
        [string]$Manifest.size -cnotmatch '\A[1-9][0-9]{0,7}\z' -or [long]$Manifest.size -gt 64MB) {
        throw 'Release identity does not match this acceptance run.'
    }
    # The real service/updater independently verifies Ed25519. This projection
    # binds the separately observed HTTPS response and staged files to that run.
    return [pscustomobject]@{
        Version = $target
        Channel = [string]$Manifest.channel
        Size = [long]$Manifest.size
        Sha256 = $Manifest.sha256.ToLowerInvariant()
        Signature = $Manifest.signature
    }
}

function Write-PmmanAcceptanceResult {
    param([string]$Path, $Result)
    if (!$Path) { return }
    $path = [IO.Path]::GetFullPath($Path)
    if ([IO.Path]::GetExtension($path) -ine '.json') { throw 'Expected a new JSON evidence file.' }
    $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
    $output = [IO.File]::Open($path, 'CreateNew', 'Write', 'None')
    try {
        $data = [Text.UTF8Encoding]::new($false).GetBytes(($Result | ConvertTo-Json -Depth 6))
        $output.Write($data, 0, $data.Length)
    } finally { $output.Dispose() }
}

Export-ModuleMember -Function Assert-PmmanAcceptanceGuest,Assert-PmmanPublicHost,Assert-PmmanTestProfile,Get-PmmanPublicBase,Invoke-PmmanMaster,
    Start-PmmanAcceptanceService,Wait-PmmanServiceReady,Invoke-PmmanAcceptanceIpc,Stop-PmmanAcceptanceProcess,
    Get-PmmanReleaseIdentity,Test-PmmanUpgrade,Write-PmmanAcceptanceResult
