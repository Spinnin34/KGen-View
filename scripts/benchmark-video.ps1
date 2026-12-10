param(
    [string]$Executable,
    [Parameter(Mandatory = $true)][string]$Video,
    [ValidateRange(1, 100)][int]$Iterations = 10,
    [string]$OutputPath
)
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($PSScriptRoot)) { $PSScriptRoot = Split-Path -Parent $MyInvocation.MyCommand.Path }
if ([string]::IsNullOrWhiteSpace($Executable)) { $Executable = Join-Path $PSScriptRoot '..\target\release\kgen-view.exe' }
if ([string]::IsNullOrWhiteSpace($OutputPath)) { $OutputPath = Join-Path $PSScriptRoot '..\target\video-performance-results.json' }
$Executable = (Resolve-Path -LiteralPath $Executable).Path
$Video = (Resolve-Path -LiteralPath $Video).Path
$Samples = for ($SampleIndex = 0; $SampleIndex -lt $Iterations; $SampleIndex++) {
    $StartInfo = [Diagnostics.ProcessStartInfo]::new()
    $StartInfo.FileName = $Executable
    $StartInfo.Arguments = '--benchmark-video "' + $Video + '"'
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
        if (-not $Process.WaitForExit(20000)) {
            $Process.Kill()
            [void]$Process.WaitForExit()
            throw 'La medicion de video supero 20 segundos.'
        }
        $OutputText = $OutputRead.GetAwaiter().GetResult()
        $ErrorText = $ErrorRead.GetAwaiter().GetResult()
        if ($Process.ExitCode -ne 0) { throw "Error midiendo video (codigo $($Process.ExitCode)). Salida: $OutputText. Diagnostico: $ErrorText" }
        $Measurement = $OutputText | ConvertFrom-Json
        $Stages = foreach ($Line in ($ErrorText -split "`r?`n")) {
            if ($Line -match 'KGEN_PERF stage=([a-z0-9_]+) ms=([0-9.]+)') {
                [pscustomobject]@{ stage = $Matches[1]; ms = [double]$Matches[2] }
            }
        }
        [pscustomobject]@{
            startup_to_first_decoded_frame_ms = $Measurement.startup_to_first_decoded_frame_ms
            play_to_first_decoded_frame_ms = $Measurement.play_to_first_decoded_frame_ms
            video_output_ready_ms = $Measurement.video_output_ready_ms
            private_bytes = $Measurement.private_bytes
            peak_private_bytes = $Measurement.peak_private_bytes
            peak_working_set_bytes = $Measurement.peak_working_set_bytes
            process_id = $Process.Id
            process_cpu_ms = $Process.TotalProcessorTime.TotalMilliseconds
            stages = @($Stages)
        }
    } finally { $Process.Dispose() }
}
$Times = @($Samples.startup_to_first_decoded_frame_ms | Sort-Object)
$PlayTimes = @($Samples.play_to_first_decoded_frame_ms | Sort-Object)
$PeakPrivateTimes = @($Samples.peak_private_bytes | Sort-Object)
$PeakWorkingSetTimes = @($Samples.peak_working_set_bytes | Sort-Object)
$CpuTimes = @($Samples.process_cpu_ms | Sort-Object)
$OutputTimes = @($Samples.video_output_ready_ms | Where-Object { $null -ne $_ } | Sort-Object)
$OutputMedian = $null
$OutputP95 = $null
if ($OutputTimes.Count -gt 0) {
    $OutputMedian = $OutputTimes[[Math]::Floor($OutputTimes.Count / 2)]
    $OutputP95 = $OutputTimes[[Math]::Max(0, [Math]::Ceiling($OutputTimes.Count * 0.95) - 1)]
}
$StageNames = @($Samples | ForEach-Object { $_.stages | ForEach-Object { $_.stage } } | Sort-Object -Unique)
$StageSummary = foreach ($Name in $StageNames) {
    $StageTimes = @($Samples | ForEach-Object { $_.stages | Where-Object stage -eq $Name | Select-Object -ExpandProperty ms } | Sort-Object)
    if ($StageTimes.Count -gt 0) {
        [pscustomobject]@{
            stage = $Name
            median_ms = $StageTimes[[Math]::Floor($StageTimes.Count / 2)]
            p95_ms = $StageTimes[[Math]::Max(0, [Math]::Ceiling($StageTimes.Count * 0.95) - 1)]
        }
    }
}
$Report = [pscustomobject]@{
    generated_utc = [DateTime]::UtcNow.ToString('o')
    executable = $Executable
    video = $Video
    iterations = $Iterations
    note = 'Cada muestra inicia un proceso nuevo de LibVLC con salidas dummy; no crea una ventana ni reproduce audio. El primer fotograma decodificado permite comparar el motor, pero no sustituye video_output_ready/video_first_frame de la reproduccion visible.'
    median_startup_to_first_decoded_frame_ms = $Times[[Math]::Floor($Times.Count / 2)]
    p95_startup_to_first_decoded_frame_ms = $Times[[Math]::Max(0, [Math]::Ceiling($Times.Count * 0.95) - 1)]
    stages = @($StageSummary)
    samples = @($Samples)
    median_play_to_first_decoded_frame_ms = $PlayTimes[[Math]::Floor($PlayTimes.Count / 2)]
    p95_play_to_first_decoded_frame_ms = $PlayTimes[[Math]::Max(0, [Math]::Ceiling($PlayTimes.Count * 0.95) - 1)]
    median_peak_private_bytes = $PeakPrivateTimes[[Math]::Floor($PeakPrivateTimes.Count / 2)]
    p95_peak_private_bytes = $PeakPrivateTimes[[Math]::Max(0, [Math]::Ceiling($PeakPrivateTimes.Count * 0.95) - 1)]
    median_peak_working_set_bytes = $PeakWorkingSetTimes[[Math]::Floor($PeakWorkingSetTimes.Count / 2)]
    p95_peak_working_set_bytes = $PeakWorkingSetTimes[[Math]::Max(0, [Math]::Ceiling($PeakWorkingSetTimes.Count * 0.95) - 1)]
    median_process_cpu_ms = $CpuTimes[[Math]::Floor($CpuTimes.Count / 2)]
    p95_process_cpu_ms = $CpuTimes[[Math]::Max(0, [Math]::Ceiling($CpuTimes.Count * 0.95) - 1)]
    median_video_output_ready_ms = $OutputMedian
    p95_video_output_ready_ms = $OutputP95
}
$OutputDirectory = Split-Path -Parent $OutputPath
if ($OutputDirectory) { New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null }
$Report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $OutputPath -Encoding UTF8
$StageSummary | Format-Table -AutoSize
[pscustomobject]@{
    iterations = $Iterations
    median_startup_to_first_decoded_frame_ms = $Report.median_startup_to_first_decoded_frame_ms
    p95_startup_to_first_decoded_frame_ms = $Report.p95_startup_to_first_decoded_frame_ms
    median_play_to_first_decoded_frame_ms = $Report.median_play_to_first_decoded_frame_ms
    p95_play_to_first_decoded_frame_ms = $Report.p95_play_to_first_decoded_frame_ms
    median_peak_private_bytes = $Report.median_peak_private_bytes
    p95_peak_private_bytes = $Report.p95_peak_private_bytes
    median_peak_working_set_bytes = $Report.median_peak_working_set_bytes
    p95_peak_working_set_bytes = $Report.p95_peak_working_set_bytes
    median_process_cpu_ms = $Report.median_process_cpu_ms
    p95_process_cpu_ms = $Report.p95_process_cpu_ms
    median_video_output_ready_ms = $Report.median_video_output_ready_ms
    p95_video_output_ready_ms = $Report.p95_video_output_ready_ms
} | Format-List
Write-Output "Informe: $OutputPath"
