param(
    [string]$Executable,
    [Parameter(Mandatory = $true)][string]$Entry,
    [ValidateRange(1, 100)][int]$Iterations = 10,
    [string]$OutputPath
)
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($PSScriptRoot)) { $PSScriptRoot = Split-Path -Parent $MyInvocation.MyCommand.Path }
if ([string]::IsNullOrWhiteSpace($Executable)) { $Executable = Join-Path $PSScriptRoot '..\target\release\kgen-view.exe' }
if ([string]::IsNullOrWhiteSpace($OutputPath)) { $OutputPath = Join-Path $PSScriptRoot '..\target\catalog-performance-results.json' }
$Executable = (Resolve-Path -LiteralPath $Executable).Path
$Entry = (Resolve-Path -LiteralPath $Entry).Path
$Samples = for ($SampleIndex = 0; $SampleIndex -lt $Iterations; $SampleIndex++) {
    $StartInfo = [Diagnostics.ProcessStartInfo]::new()
    $StartInfo.FileName = $Executable
    $StartInfo.Arguments = '--benchmark-catalog "' + $Entry + '"'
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
        if (-not $Process.WaitForExit(60000)) {
            $Process.Kill()
            [void]$Process.WaitForExit()
            throw 'El escaneo de catalogo supero 60 segundos.'
        }
        $OutputText = $OutputRead.GetAwaiter().GetResult()
        $ErrorText = $ErrorRead.GetAwaiter().GetResult()
        if ($Process.ExitCode -ne 0) { throw "Error midiendo catalogo (codigo $($Process.ExitCode)): $ErrorText" }
        $Measurement = $OutputText | ConvertFrom-Json
        $Measurement | Add-Member -NotePropertyName process_id -NotePropertyValue $Process.Id
        $Measurement | Add-Member -NotePropertyName process_cpu_ms -NotePropertyValue $Process.TotalProcessorTime.TotalMilliseconds
        $Measurement
    } finally { $Process.Dispose() }
}
$Times = @($Samples.elapsed_ms | Sort-Object)
$PrivateBytes = @($Samples.private_bytes | Sort-Object)
$PeakPrivateBytes = @($Samples.peak_private_bytes | Sort-Object)
$PeakWorkingSets = @($Samples.peak_working_set_bytes | Sort-Object)
$CpuTimes = @($Samples.process_cpu_ms | Sort-Object)
$Report = [pscustomobject]@{
    generated_utc = [DateTime]::UtcNow.ToString('o')
    executable = $Executable
    entry = $Entry
    files = $Samples[0].files
    iterations = $Iterations
    median_ms = $Times[[Math]::Floor($Times.Count / 2)]
    p95_ms = $Times[[Math]::Max(0, [Math]::Ceiling($Times.Count * 0.95) - 1)]
    private_bytes_median = $PrivateBytes[[Math]::Floor($PrivateBytes.Count / 2)]
    peak_private_bytes_median = $PeakPrivateBytes[[Math]::Floor($PeakPrivateBytes.Count / 2)]
    peak_private_bytes_p95 = $PeakPrivateBytes[[Math]::Max(0, [Math]::Ceiling($PeakPrivateBytes.Count * 0.95) - 1)]
    peak_working_set_median = $PeakWorkingSets[[Math]::Floor($PeakWorkingSets.Count / 2)]
    peak_working_set_p95 = $PeakWorkingSets[[Math]::Max(0, [Math]::Ceiling($PeakWorkingSets.Count * 0.95) - 1)]
    process_cpu_ms_median = $CpuTimes[[Math]::Floor($CpuTimes.Count / 2)]
    process_cpu_ms_p95 = $CpuTimes[[Math]::Max(0, [Math]::Ceiling($CpuTimes.Count * 0.95) - 1)]
    managed_peak_bytes = ($Samples.managed_peak_bytes | Measure-Object -Maximum).Maximum
    note = 'Proceso nuevo por muestra; la cache de archivos del sistema operativo no se vacia. Entry debe ser un archivo dentro de la carpeta que se quiere medir.'
    samples = @($Samples)
}
$OutputDirectory = Split-Path -Parent $OutputPath
if ($OutputDirectory) { New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null }
$Report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $OutputPath -Encoding UTF8
$Report | Select-Object files, iterations, median_ms, p95_ms, process_cpu_ms_median, process_cpu_ms_p95, private_bytes_median, peak_private_bytes_median, peak_private_bytes_p95, peak_working_set_median, peak_working_set_p95, managed_peak_bytes | Format-List
Write-Output "Informe: $OutputPath"
