param(
    [string]$Executable = (Join-Path $PSScriptRoot '..\target\release\kgen-view.exe'),
    [string]$FixtureDirectory = (Join-Path $PSScriptRoot '..\target\performance-fixtures'),
    [string[]]$ImagePath,
    [ValidateRange(1, 100)][int]$Iterations = 10,
    [switch]$Original,
    [string]$OutputPath = (Join-Path $PSScriptRoot '..\target\performance-results.json')
)
$ErrorActionPreference = 'Stop'
$Executable = (Resolve-Path -LiteralPath $Executable).Path

function Get-Percentile {
    param([double[]]$Values, [double]$Percentile)
    $Sorted = @($Values | Sort-Object)
    if (-not $Sorted) { return 0.0 }
    $Index = [Math]::Max(0, [Math]::Ceiling($Sorted.Count * $Percentile) - 1)
    $Sorted[$Index]
}

if ($ImagePath) {
    $Images = @($ImagePath | ForEach-Object { Get-Item -LiteralPath $_ })
} else {
    $FixtureDirectory = (Resolve-Path -LiteralPath $FixtureDirectory).Path
    $Images = @(Get-ChildItem -LiteralPath $FixtureDirectory -File |
        Where-Object { $_.Extension -in '.jpg', '.jpeg', '.png', '.gif', '.tif', '.tiff', '.svg', '.jxl', '.webp' })
}
if (-not $Images) { throw 'No hay imágenes de prueba en el directorio indicado.' }
$Results = foreach ($Image in $Images) {
    $Samples = for ($SampleIndex = 0; $SampleIndex -lt $Iterations; $SampleIndex++) {
        $StartInfo = [Diagnostics.ProcessStartInfo]::new()
        $StartInfo.FileName = $Executable
        $StartInfo.Arguments = '--benchmark-image "' + $Image.FullName + '"'
        if ($Original) { $StartInfo.Arguments += ' --original' }
        $StartInfo.UseShellExecute = $false
        $StartInfo.CreateNoWindow = $true
        $StartInfo.RedirectStandardOutput = $true
        $StartInfo.RedirectStandardError = $true
        $StartInfo.EnvironmentVariables['KGEN_PERF'] = '1'
        $Process = [Diagnostics.Process]::new()
        $Process.StartInfo = $StartInfo
        try {
            [void]$Process.Start()
            $OutputRead = $Process.StandardOutput.ReadToEndAsync()
            $ErrorRead = $Process.StandardError.ReadToEndAsync()
            if (-not $Process.WaitForExit(60000)) {
                $Process.Kill()
                [void]$Process.WaitForExit()
                throw 'La medición superó 60 segundos.'
            }
            $OutputText = $OutputRead.GetAwaiter().GetResult()
            $ErrorText = $ErrorRead.GetAwaiter().GetResult()
            if ($Process.ExitCode -ne 0) { throw "Error midiendo $($Image.Name): $ErrorText" }
            $Measurement = $OutputText | ConvertFrom-Json
            $Measurement | Add-Member -NotePropertyName process_id -NotePropertyValue $Process.Id
            $Measurement | Add-Member -NotePropertyName process_cpu_ms -NotePropertyValue $Process.TotalProcessorTime.TotalMilliseconds
            $Measurement | Add-Member -NotePropertyName stages -NotePropertyValue @(
                [regex]::Matches($ErrorText, 'KGEN_PERF stage=([a-z0-9_]+) ms=([0-9.]+)') | ForEach-Object {
                    [pscustomobject]@{ stage = $_.Groups[1].Value; ms = [double]$_.Groups[2].Value }
                }
            )
            $Measurement
        } finally { $Process.Dispose() }
    }
    $Times = @($Samples.elapsed_ms)
    $PrivateBytes = @($Samples.private_bytes)
    $PeakPrivateBytes = @($Samples.peak_private_bytes)
    $WorkingSets = @($Samples.peak_working_set_bytes)
    $CpuTimes = @($Samples.process_cpu_ms)
    $StageNames = @($Samples | ForEach-Object { $_.stages | ForEach-Object stage } | Sort-Object -Unique)
    $StageSummary = foreach ($Name in $StageNames) {
        $StageTimes = @($Samples | ForEach-Object {
            $_.stages | Where-Object stage -eq $Name | Select-Object -ExpandProperty ms
        })
        [pscustomobject]@{
            stage = $Name
            samples = $StageTimes.Count
            median_ms = Get-Percentile $StageTimes 0.50
            p95_ms = Get-Percentile $StageTimes 0.95
        }
    }
    [pscustomobject]@{
        image = $Image.Name
        iterations = $Iterations
        quality = $(if ($Original) { 'original' } else { 'preview-1920x1080' })
        median_ms = Get-Percentile $Times 0.50
        p95_ms = Get-Percentile $Times 0.95
        private_bytes_median = Get-Percentile $PrivateBytes 0.50
        private_bytes_p95 = Get-Percentile $PrivateBytes 0.95
        peak_private_bytes_median = Get-Percentile $PeakPrivateBytes 0.50
        peak_private_bytes_p95 = Get-Percentile $PeakPrivateBytes 0.95
        peak_working_set_median = Get-Percentile $WorkingSets 0.50
        peak_working_set_p95 = Get-Percentile $WorkingSets 0.95
        process_cpu_ms_median = Get-Percentile $CpuTimes 0.50
        process_cpu_ms_p95 = Get-Percentile $CpuTimes 0.95
        peak_working_set_bytes = ($Samples.peak_working_set_bytes | Measure-Object -Maximum).Maximum
        managed_peak_bytes = ($Samples.managed_peak_bytes | Measure-Object -Maximum).Maximum
        stages = @($StageSummary)
        samples = @($Samples)
    }
}
$Report = [pscustomobject]@{
    generated_utc = [DateTime]::UtcNow.ToString('o')
    executable = $Executable
    logical_processors = [Environment]::ProcessorCount
    note = 'Fresh process per sample; the OS file cache is not purged. Decoder measurements do not include the window or GPU.'
    results = @($Results)
}
$Report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $OutputPath -Encoding UTF8
$Results | Select-Object image, quality, median_ms, p95_ms, process_cpu_ms_median, process_cpu_ms_p95, private_bytes_median, peak_private_bytes_median, peak_private_bytes_p95, peak_working_set_median, peak_working_set_p95, managed_peak_bytes | Format-Table -AutoSize
Write-Output "Informe: $OutputPath"
foreach ($Result in $Results) {
    Write-Output $Result.image
    $Result.stages | Format-Table stage, samples, median_ms, p95_ms -AutoSize
}
