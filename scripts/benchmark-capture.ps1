param(
    [string]$Executable = (Join-Path $PSScriptRoot '..\target\release\kgen-view.exe'),
    [ValidateSet('dxgi', 'bitblt')][string[]]$Backend = @('dxgi', 'bitblt'),
    [ValidateRange(1, 100)][int]$Iterations = 10,
    [string]$OutputPath = (Join-Path $PSScriptRoot '..\target\capture-performance-results.json')
)
$ErrorActionPreference = 'Stop'
$Executable = (Resolve-Path -LiteralPath $Executable).Path

function Get-Percentile {
    param([double[]]$Values, [double]$Percentile)
    $Sorted = @($Values | Sort-Object)
    if (-not $Sorted) { return 0.0 }
    $Index = [Math]::Max(0, [Math]::Ceiling($Sorted.Count * $Percentile) - 1)
    return [double]$Sorted[$Index]
}

$Results = foreach ($BackendName in $Backend) {
    $Samples = [Collections.Generic.List[object]]::new()
    $Failures = [Collections.Generic.List[string]]::new()
    for ($SampleIndex = 0; $SampleIndex -lt $Iterations; $SampleIndex++) {
        $StartInfo = [Diagnostics.ProcessStartInfo]::new()
        $StartInfo.FileName = $Executable
        $StartInfo.Arguments = '--benchmark-capture ' + $BackendName
        $StartInfo.UseShellExecute = $false
        $StartInfo.CreateNoWindow = $true
        $StartInfo.RedirectStandardOutput = $true
        $StartInfo.RedirectStandardError = $true
        $Process = [Diagnostics.Process]::new()
        $Process.StartInfo = $StartInfo
        try {
            [void]$Process.Start()
            $OutputRead = $Process.StandardOutput.ReadToEndAsync()
            $ErrorRead = $Process.StandardError.ReadToEndAsync()
            if (-not $Process.WaitForExit(20000)) {
                $Process.Kill()
                [void]$Process.WaitForExit()
                throw 'Capture probe exceeded 20 seconds.'
            }
            $OutputText = $OutputRead.GetAwaiter().GetResult()
            $ErrorText = $ErrorRead.GetAwaiter().GetResult()
            if ($Process.ExitCode -ne 0) {
                throw "Exit code $($Process.ExitCode): $ErrorText"
            }
            $Measurement = $OutputText | ConvertFrom-Json
            $Samples.Add([pscustomobject]@{
                backend = $Measurement.backend
                elapsed_ms = $Measurement.elapsed_ms
                width = $Measurement.width
                height = $Measurement.height
                pixel_bytes = $Measurement.pixel_bytes
                private_bytes = $Measurement.private_bytes
                peak_private_bytes = $Measurement.peak_private_bytes
                peak_working_set_bytes = $Measurement.peak_working_set_bytes
                managed_peak_bytes = $Measurement.managed_peak_bytes
                process_id = $Process.Id
                process_cpu_ms = $Process.TotalProcessorTime.TotalMilliseconds
            })
        } catch {
            $Failures.Add("sample $($SampleIndex + 1): $($_.Exception.Message)")
        } finally {
            $Process.Dispose()
        }
    }

    $SuccessfulSamples = @($Samples.ToArray())
    $Times = @($SuccessfulSamples | ForEach-Object elapsed_ms)
    $CpuTimes = @($SuccessfulSamples | ForEach-Object process_cpu_ms)
    $PrivateBytes = @($SuccessfulSamples | ForEach-Object private_bytes)
    $PeakPrivate = @($SuccessfulSamples | ForEach-Object peak_private_bytes)
    $PeakWorkingSet = @($SuccessfulSamples | ForEach-Object peak_working_set_bytes)
    $ManagedPeak = @($SuccessfulSamples | ForEach-Object managed_peak_bytes)
    [pscustomobject]@{
        backend = $BackendName
        requested_iterations = $Iterations
        completed_iterations = $SuccessfulSamples.Count
        median_ms = Get-Percentile $Times 0.50
        p95_ms = Get-Percentile $Times 0.95
        median_process_cpu_ms = Get-Percentile $CpuTimes 0.50
        p95_process_cpu_ms = Get-Percentile $CpuTimes 0.95
        median_private_bytes = Get-Percentile $PrivateBytes 0.50
        median_peak_private_bytes = Get-Percentile $PeakPrivate 0.50
        median_peak_working_set_bytes = Get-Percentile $PeakWorkingSet 0.50
        median_managed_peak_bytes = Get-Percentile $ManagedPeak 0.50
        width = $(if ($SuccessfulSamples.Count) { $SuccessfulSamples[0].width } else { $null })
        height = $(if ($SuccessfulSamples.Count) { $SuccessfulSamples[0].height } else { $null })
        failures = @($Failures.ToArray())
        samples = $SuccessfulSamples
    }
}

$Report = [pscustomobject]@{
    generated_utc = [DateTime]::UtcNow.ToString('o')
    executable = $Executable
    iterations_per_backend = $Iterations
    note = 'Each sample uses a fresh process and captures the virtual desktop into a temporary DIB; no image file is written. Elapsed time includes DIB setup, backend capture, and DXGI non-empty validation. OS caches are not purged.'
    results = @($Results)
}
$OutputDirectory = Split-Path -Parent $OutputPath
if ($OutputDirectory) { New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null }
$Report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $OutputPath -Encoding UTF8
$Results | Select-Object backend, requested_iterations, completed_iterations, width, height, median_ms, p95_ms, median_process_cpu_ms, median_private_bytes, median_peak_private_bytes, median_peak_working_set_bytes, median_managed_peak_bytes | Format-Table -AutoSize
foreach ($Result in $Results) {
    if ($Result.failures.Count) {
        Write-Output "Failures for $($Result.backend):"
        $Result.failures | ForEach-Object { Write-Output "  $_" }
    }
}
Write-Output "Report: $OutputPath"
if (-not @($Results | Where-Object completed_iterations -gt 0)) {
    throw 'No capture backend completed a sample.'
}
