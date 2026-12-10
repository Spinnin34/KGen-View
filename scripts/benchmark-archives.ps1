param(
    [Parameter(Mandatory)][string[]]$ArchivePath,
    [string[]]$MemberName,
    [string]$Executable = (Join-Path $PSScriptRoot '..\target\release\kgen-view.exe'),
    [ValidateRange(1, 100)][int]$Iterations = 20,
    [switch]$Original,
    [string]$OutputPath = (Join-Path $PSScriptRoot '..\target\archive-benchmark-results.json')
)
$ErrorActionPreference = 'Stop'
$Executable = (Resolve-Path -LiteralPath $Executable).Path
if (-not $ArchivePath) { throw 'Indica al menos un archivo ZIP o CBZ.' }

function Get-Percentile {
    param([double[]]$Values, [double]$Percentile)
    $Sorted = @($Values | Sort-Object)
    if (-not $Sorted) { return 0.0 }
    $Index = [Math]::Max(0, [Math]::Ceiling($Sorted.Count * $Percentile) - 1)
    $Sorted[$Index]
}

$Cases = foreach ($ArchiveInput in $ArchivePath) {
    $Archive = Get-Item -LiteralPath $ArchiveInput
    $Members = if ($MemberName) { @($MemberName) } else { @('') }
    foreach ($Member in $Members) {
        $Samples = for ($Iteration = 0; $Iteration -lt $Iterations; $Iteration++) {
            $StartInfo = [Diagnostics.ProcessStartInfo]::new()
            $StartInfo.FileName = $Executable
            $StartInfo.UseShellExecute = $false
            $StartInfo.CreateNoWindow = $true
            $StartInfo.RedirectStandardOutput = $true
            $StartInfo.RedirectStandardError = $true
            $StartInfo.EnvironmentVariables['KGEN_PERF'] = '1'
            $StartInfo.Arguments = '--benchmark-archive "' + $Archive.FullName + '"'
            if ($Member) { $StartInfo.Arguments += ' "' + $Member + '"' }
            if ($Original) { $StartInfo.Arguments += ' --original' }

            $Process = [Diagnostics.Process]::new()
            $Process.StartInfo = $StartInfo
            try {
                [void]$Process.Start()
                $OutputRead = $Process.StandardOutput.ReadToEndAsync()
                $ErrorRead = $Process.StandardError.ReadToEndAsync()
                if (-not $Process.WaitForExit(60000)) {
                    $Process.Kill()
                    [void]$Process.WaitForExit()
                    throw "La medicion supero 60 segundos: $($Archive.Name)"
                }
                $OutputText = $OutputRead.GetAwaiter().GetResult()
                $ErrorText = $ErrorRead.GetAwaiter().GetResult()
                if ($Process.ExitCode -ne 0) {
                    throw "Error midiendo $($Archive.Name) ($Member): $ErrorText"
                }
                $Measurement = $OutputText | ConvertFrom-Json
                $Measurement | Add-Member -NotePropertyName process_id -NotePropertyValue $Process.Id
                $Measurement | Add-Member -NotePropertyName process_cpu_ms -NotePropertyValue $Process.TotalProcessorTime.TotalMilliseconds
                $Stages = @([regex]::Matches($ErrorText, 'KGEN_PERF stage=([a-z0-9_]+) ms=([0-9.]+)') | ForEach-Object {
                    [pscustomobject]@{ stage = $_.Groups[1].Value; ms = [double]$_.Groups[2].Value }
                })
                [pscustomobject]@{ result = $Measurement; stages = $Stages }
            } finally { $Process.Dispose() }
        }

        $StageNames = @($Samples | ForEach-Object { $_.stages | ForEach-Object stage } | Sort-Object -Unique)
        $StageSummary = foreach ($Name in $StageNames) {
            $Times = @($Samples | ForEach-Object {
                $_.stages | Where-Object stage -eq $Name | Select-Object -ExpandProperty ms
            })
            [pscustomobject]@{
                stage = $Name
                samples = $Times.Count
                median_ms = Get-Percentile $Times 0.50
                p95_ms = Get-Percentile $Times 0.95
            }
        }
        $Elapsed = @($Samples | ForEach-Object { $_.result.elapsed_ms })
        $Private = @($Samples | ForEach-Object { $_.result.private_bytes })
        $PeakPrivate = @($Samples | ForEach-Object { $_.result.peak_private_bytes })
        $WorkingSet = @($Samples | ForEach-Object { $_.result.peak_working_set_bytes })
        $CpuTimes = @($Samples | ForEach-Object { $_.result.process_cpu_ms })
        [pscustomobject]@{
            archive = $Archive.FullName
            member = $Member
            iterations = $Iterations
            elapsed_median_ms = Get-Percentile $Elapsed 0.50
            elapsed_p95_ms = Get-Percentile $Elapsed 0.95
            private_bytes_median = Get-Percentile $Private 0.50
            private_bytes_p95 = Get-Percentile $Private 0.95
            peak_private_bytes_median = Get-Percentile $PeakPrivate 0.50
            peak_private_bytes_p95 = Get-Percentile $PeakPrivate 0.95
            peak_working_set_median = Get-Percentile $WorkingSet 0.50
            peak_working_set_p95 = Get-Percentile $WorkingSet 0.95
            process_cpu_ms_median = Get-Percentile $CpuTimes 0.50
            process_cpu_ms_p95 = Get-Percentile $CpuTimes 0.95
            stages = @($StageSummary)
            samples = @($Samples)
        }
    }
}

$Report = [pscustomobject]@{
    generated_utc = [DateTime]::UtcNow.ToString('o')
    executable = $Executable
    iterations = $Iterations
    original = [bool]$Original
    note = 'Cada muestra es un proceso nuevo. La cache del sistema operativo permanece activa; la memoria la mide GetProcessMemoryInfo.'
    results = @($Cases)
}
$Report | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $OutputPath -Encoding UTF8
foreach ($Case in $Cases) {
    Write-Output ("{0} :: {1}" -f $Case.archive, $Case.member)
    $Case | Select-Object iterations, elapsed_median_ms, elapsed_p95_ms, process_cpu_ms_median, process_cpu_ms_p95, private_bytes_median, private_bytes_p95, peak_private_bytes_median, peak_private_bytes_p95, peak_working_set_median, peak_working_set_p95 | Format-List
    $Case.stages | Format-Table stage, samples, median_ms, p95_ms -AutoSize
}
Write-Output "Informe: $OutputPath"
