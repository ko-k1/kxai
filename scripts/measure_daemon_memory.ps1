param(
    [Parameter(Mandatory = $true)]
    [string]$Executable,
    [Parameter(Mandatory = $true)]
    [int]$TcpPort,
    [Parameter(Mandatory = $true)]
    [int]$HttpPort
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Net.Http

function Measure-ProcessMemory {
    param(
        [Parameter(Mandatory = $true)]
        [int]$ProcessId,
        [int]$Samples = 10
    )

    $workingSet = @()
    $privateBytes = @()
    for ($index = 0; $index -lt $Samples; $index++) {
        $process = Get-Process -Id $ProcessId -ErrorAction Stop
        $workingSet += [long]$process.WorkingSet64
        $privateBytes += [long]$process.PrivateMemorySize64
        Start-Sleep -Milliseconds 250
    }
    @{
        working_set = $workingSet
        private_bytes = $privateBytes
    }
}

function Get-Distribution {
    param([long[]]$Values)

    $sorted = @($Values | Sort-Object)
    $middle = [int][math]::Floor($sorted.Count / 2)
    $median = if (($sorted.Count % 2) -eq 0) {
        [long](($sorted[$middle - 1] + $sorted[$middle]) / 2)
    }
    else {
        [long]$sorted[$middle]
    }
    $p95Index = [math]::Min(
        $sorted.Count - 1,
        [int][math]::Ceiling($sorted.Count * 0.95) - 1
    )
    @{
        median = $median
        p95 = [long]$sorted[$p95Index]
        minimum = [long]$sorted[0]
        maximum = [long]$sorted[-1]
        samples = $sorted.Count
    }
}

$executablePath = [System.IO.Path]::GetFullPath($Executable)
if (-not [System.IO.File]::Exists($executablePath)) {
    throw "daemon executable does not exist: $executablePath"
}

$temporaryRoot = [System.IO.Path]::GetFullPath(
    [System.IO.Path]::Combine(
        [System.IO.Path]::GetTempPath(),
        "koteli-memory-probe-$([guid]::NewGuid().ToString('N'))"
    )
)
$temporaryPrefix = [System.IO.Path]::GetFullPath(
    [System.IO.Path]::GetTempPath()
)
if (-not $temporaryRoot.StartsWith(
    $temporaryPrefix,
    [System.StringComparison]::OrdinalIgnoreCase
)) {
    throw "refusing to use a temporary directory outside the system temp root"
}

New-Item -ItemType Directory -Path $temporaryRoot | Out-Null
$stdoutPath = Join-Path $temporaryRoot "daemon.stdout.log"
$stderrPath = Join-Path $temporaryRoot "daemon.stderr.log"
$process = $null
$client = $null

try {
    $arguments = @(
        "--port", $TcpPort,
        "--http-port", $HttpPort,
        "--repo-path", $temporaryRoot,
        "--llm-provider", "mock"
    )
    $process = Start-Process `
        -FilePath $executablePath `
        -ArgumentList $arguments `
        -WorkingDirectory $temporaryRoot `
        -WindowStyle Hidden `
        -RedirectStandardOutput $stdoutPath `
        -RedirectStandardError $stderrPath `
        -PassThru

    $statusUri = "http://127.0.0.1:$HttpPort/api/status"
    $eventsUri = "http://127.0.0.1:$HttpPort/api/events"
    $client = [System.Net.Http.HttpClient]::new()
    $client.Timeout = [TimeSpan]::FromSeconds(5)

    $ready = $false
    for ($attempt = 0; $attempt -lt 60; $attempt++) {
        if ($process.HasExited) {
            throw "daemon exited before the memory probe became ready"
        }
        try {
            $response = $client.GetAsync($statusUri).GetAwaiter().GetResult()
            $ready = $response.IsSuccessStatusCode
            $response.Dispose()
            if ($ready) {
                break
            }
        }
        catch {
            Start-Sleep -Milliseconds 250
        }
    }
    if (-not $ready) {
        throw "daemon status endpoint did not become ready"
    }

    Start-Sleep -Seconds 2
    $idle = Measure-ProcessMemory -ProcessId $process.Id

    for ($request = 0; $request -lt 200; $request++) {
        $response = $client.GetAsync($statusUri).GetAwaiter().GetResult()
        if (-not $response.IsSuccessStatusCode) {
            throw "status request failed with $($response.StatusCode)"
        }
        $response.Dispose()
    }
    for ($subscription = 0; $subscription -lt 50; $subscription++) {
        $response = $client.GetAsync(
            $eventsUri,
            [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead
        ).GetAwaiter().GetResult()
        if (-not $response.IsSuccessStatusCode) {
            throw "event subscription failed with $($response.StatusCode)"
        }
        $response.Dispose()
    }

    Start-Sleep -Seconds 2
    $retained = Measure-ProcessMemory -ProcessId $process.Id

    @{
        executable = $executablePath
        process_id = $process.Id
        workload = @{
            status_requests = 200
            disconnected_event_subscriptions = 50
        }
        idle = @{
            working_set_bytes = Get-Distribution $idle.working_set
            private_bytes = Get-Distribution $idle.private_bytes
        }
        retained = @{
            working_set_bytes = Get-Distribution $retained.working_set
            private_bytes = Get-Distribution $retained.private_bytes
        }
    } | ConvertTo-Json -Depth 6
}
finally {
    if ($null -ne $client) {
        $client.Dispose()
    }
    if ($null -ne $process -and -not $process.HasExited) {
        $resolved = Get-Process -Id $process.Id -ErrorAction Stop
        $resolvedPath = [System.IO.Path]::GetFullPath($resolved.Path)
        if (-not $resolvedPath.Equals(
            $executablePath,
            [System.StringComparison]::OrdinalIgnoreCase
        )) {
            throw "refusing to stop PID $($process.Id): expected $executablePath, got $resolvedPath"
        }
        Stop-Process -Id $process.Id
        $process.WaitForExit(5000) | Out-Null
    }
    if ([System.IO.Directory]::Exists($temporaryRoot)) {
        Remove-Item -LiteralPath $temporaryRoot -Recurse -Force
    }
}
