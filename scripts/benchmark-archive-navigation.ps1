param(
    [Parameter(Mandatory)][string[]]$Path,
    [string]$Executable = (Join-Path $PSScriptRoot '..\target\release\kgen-view.exe'),
    [ValidateRange(1, 100)][int]$Iterations = 20,
    [ValidateRange(1, 100)][int]$Navigations = 1,
    [ValidateSet('immediate', 'prefetched')][string]$Mode = 'prefetched',
    [ValidateRange(1, 180)][int]$TimeoutSeconds = 60,
    [string]$OutputPath = (Join-Path $PSScriptRoot '..\target\archive-navigation-results.json')
)
$ErrorActionPreference = 'Stop'
$Executable = (Resolve-Path -LiteralPath $Executable).Path
$Targets = @($Path | ForEach-Object { Get-Item -LiteralPath $_ })
if (-not $Targets) { throw 'No hay rutas de entrada para medir.' }

if (-not ('KGenBenchmarkWindow' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class KGenBenchmarkWindow {
    [DllImport("user32.dll", SetLastError=true)]
    public static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
}
'@
}

function Read-PerfLog {
    param([string]$LogPath)
    try { [string](Get-Content -LiteralPath $LogPath -Raw -ErrorAction Stop) } catch { '' }
}

function Get-PerfRecords {
    param([string]$Text)
    $Stages = @([regex]::Matches($Text, 'KGEN_PERF stage=([a-z0-9_]+) ms=([0-9.]+)') | ForEach-Object {
        [pscustomobject]@{ stage = $_.Groups[1].Value; ms = [double]$_.Groups[2].Value }
    })
    $Events = @([regex]::Matches($Text, 'KGEN_PERF event=([a-z0-9_]+)') | ForEach-Object {
        $_.Groups[1].Value
    })
    [pscustomobject]@{ stages = $Stages; events = $Events }
}

function Update-PeakMemory {
    param($Process, [ref]$PrivateBytes, [ref]$WorkingSetBytes)
    try {
        $Process.Refresh()
        $PrivateBytes.Value = [Math]::Max($PrivateBytes.Value, $Process.PrivateMemorySize64)
        $WorkingSetBytes.Value = [Math]::Max($WorkingSetBytes.Value, $Process.WorkingSet64)
    } catch { }
}

function Get-Percentile {
    param([double[]]$Values, [double]$Percentile)
    $Sorted = @($Values | Sort-Object)
    if (-not $Sorted) { return 0.0 }
    $Index = [Math]::Max(0, [Math]::Ceiling($Sorted.Count * $Percentile) - 1)
    $Sorted[$Index]
}

$PreviousPerf = $env:KGEN_PERF
$env:KGEN_PERF = '1'
try {
    $Results = foreach ($Target in $Targets) {
        $Samples = for ($Iteration = 0; $Iteration -lt $Iterations; $Iteration++) {
            $ErrorPath = Join-Path ([IO.Path]::GetTempPath()) ("kgen-archive-perf-{0}.log" -f [guid]::NewGuid().ToString('N'))
            $Process = $null
            $StageValues = [Collections.Generic.List[object]]::new()
            $EventValues = [Collections.Generic.List[string]]::new()
            $PrivatePeak = 0L
            $WorkingSetPeak = 0L
            $ProcessId = 0
            $ProcessCpuMs = 0.0
            $BaselineMemory = $null
            $Deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
            $VisibleCount = 0
            $PrefetchCount = 0
            try {
                $Process = Start-Process -FilePath $Executable `
                    -ArgumentList ('"' + $Target.FullName + '"') `
                    -PassThru -WindowStyle Normal -RedirectStandardError $ErrorPath
                $ProcessId = $Process.Id

                while ([DateTime]::UtcNow -lt $Deadline) {
                    Update-PeakMemory $Process ([ref]$PrivatePeak) ([ref]$WorkingSetPeak)
                    $Records = Get-PerfRecords (Read-PerfLog $ErrorPath)
                    foreach ($Stage in $Records.stages | Select-Object -Skip $StageValues.Count) {
                        $StageValues.Add($Stage)
                        if ($Stage.stage -in @('first_visible_cold', 'first_visible_cache_hit')) { $VisibleCount++ }
                    }
                    foreach ($Event in $Records.events | Select-Object -Skip $EventValues.Count) {
                        $EventValues.Add($Event)
                        if ($Event -eq 'prefetch_cache_insert') { $PrefetchCount++ }
                    }
                    if ($VisibleCount -ge 1) { break }
                    if ($Process.HasExited) { throw "La instancia termino antes de mostrar la imagen: $($Target.FullName)" }
                    Start-Sleep -Milliseconds 25
                }
                if ($VisibleCount -lt 1) { throw "No se recibio una metrica first_visible para $($Target.FullName)." }

                if ($Mode -eq 'prefetched') {
                    while ($PrefetchCount -lt 1 -and [DateTime]::UtcNow -lt $Deadline) {
                        Update-PeakMemory $Process ([ref]$PrivatePeak) ([ref]$WorkingSetPeak)
                        $Records = Get-PerfRecords (Read-PerfLog $ErrorPath)
                        foreach ($Stage in $Records.stages | Select-Object -Skip $StageValues.Count) { $StageValues.Add($Stage) }
                        foreach ($Event in $Records.events | Select-Object -Skip $EventValues.Count) {
                            $EventValues.Add($Event)
                            if ($Event -eq 'prefetch_cache_insert') { $PrefetchCount++ }
                        }
                        if ($Process.HasExited) { throw "La instancia termino durante la precarga: $($Target.FullName)" }
                        Start-Sleep -Milliseconds 25
                    }
                    if ($PrefetchCount -lt 1) { throw "No se completo una precarga para $($Target.FullName); eventos=$($EventValues -join ',')" }
                }

                $Process.Refresh()
                $BaselineMemory = [pscustomobject]@{
                    private_bytes = $Process.PrivateMemorySize64
                    working_set_bytes = $Process.WorkingSet64
                    handle_count = $Process.HandleCount
                    thread_count = $Process.Threads.Count
                }
                $NavigationResults = [Collections.Generic.List[object]]::new()
                for ($Navigation = 1; $Navigation -le $Navigations; $Navigation++) {
                    $StageCountBefore = $StageValues.Count
                    $VisibleBefore = $VisibleCount
                    $PrefetchBefore = $PrefetchCount
                    if ($Process.MainWindowHandle -eq [IntPtr]::Zero) {
                        $WindowDeadline = [DateTime]::UtcNow.AddSeconds(5)
                        while ($Process.MainWindowHandle -eq [IntPtr]::Zero -and [DateTime]::UtcNow -lt $WindowDeadline) {
                            $Process.Refresh()
                            Start-Sleep -Milliseconds 25
                        }
                    }
                    $Window = $Process.MainWindowHandle
                    if ($Window -eq [IntPtr]::Zero) { throw "No se encontro la ventana de $($Target.FullName)." }
                    # WM_MOUSEWHEEL with delta -120 advances one image in KGen View.
                    if (-not [KGenBenchmarkWindow]::PostMessage($Window, 0x020A, [IntPtr]([long]4287102976), [IntPtr]::Zero)) {
                        throw "No se pudo enviar la rueda de navegacion a $($Target.FullName)."
                    }

                    while ($VisibleCount -le $VisibleBefore -and [DateTime]::UtcNow -lt $Deadline) {
                        Update-PeakMemory $Process ([ref]$PrivatePeak) ([ref]$WorkingSetPeak)
                        $Records = Get-PerfRecords (Read-PerfLog $ErrorPath)
                        foreach ($Stage in $Records.stages | Select-Object -Skip $StageValues.Count) {
                            $StageValues.Add($Stage)
                            if ($Stage.stage -in @('first_visible_cold', 'first_visible_cache_hit')) { $VisibleCount++ }
                        }
                        foreach ($Event in $Records.events | Select-Object -Skip $EventValues.Count) {
                            $EventValues.Add($Event)
                            if ($Event -eq 'prefetch_cache_insert') { $PrefetchCount++ }
                        }
                        if ($Process.HasExited) { throw "La instancia termino durante la navegacion: $($Target.FullName)" }
                        Start-Sleep -Milliseconds 25
                    }
                    if ($VisibleCount -le $VisibleBefore) { throw "La navegacion $Navigation agoto el tiempo para $($Target.FullName)." }
                    if ($Mode -eq 'prefetched') {
                        while ($PrefetchCount -le $PrefetchBefore -and [DateTime]::UtcNow -lt $Deadline) {
                            Update-PeakMemory $Process ([ref]$PrivatePeak) ([ref]$WorkingSetPeak)
                            $Records = Get-PerfRecords (Read-PerfLog $ErrorPath)
                            foreach ($Stage in $Records.stages | Select-Object -Skip $StageValues.Count) { $StageValues.Add($Stage) }
                            foreach ($Event in $Records.events | Select-Object -Skip $EventValues.Count) {
                                $EventValues.Add($Event)
                                if ($Event -eq 'prefetch_cache_insert') { $PrefetchCount++ }
                            }
                            if ($Process.HasExited) { throw "La instancia termino durante la precarga: $($Target.FullName)" }
                            Start-Sleep -Milliseconds 25
                        }
                        if ($PrefetchCount -le $PrefetchBefore) { throw "No se completo la precarga posterior a la navegacion: $($Target.FullName)" }
                    }
                    $VisibleStage = $StageValues | Where-Object { $_.stage -in @('first_visible_cold', 'first_visible_cache_hit') } | Select-Object -Last 1
                    $Process.Refresh()
                    $NavigationResults.Add([pscustomobject]@{
                        navigation = $Navigation
                        first_visible_stage = $VisibleStage.stage
                        first_visible_ms = $VisibleStage.ms
                        private_bytes = $Process.PrivateMemorySize64
                        working_set_bytes = $Process.WorkingSet64
                        handle_count = $Process.HandleCount
                        thread_count = $Process.Threads.Count
                        events = @($EventValues)
                        stages = @($StageValues | Select-Object -Skip $StageCountBefore)
                    })
                }

                $Process.Refresh()
                $ProcessCpuMs = $Process.TotalProcessorTime.TotalMilliseconds
                [void]$Process.CloseMainWindow()
                if (-not $Process.WaitForExit(5000)) { $Process.Kill(); [void]$Process.WaitForExit() }
                Update-PeakMemory $Process ([ref]$PrivatePeak) ([ref]$WorkingSetPeak)
                $Records = Get-PerfRecords (Read-PerfLog $ErrorPath)
                foreach ($Stage in $Records.stages | Select-Object -Skip $StageValues.Count) { $StageValues.Add($Stage) }
                foreach ($Event in $Records.events | Select-Object -Skip $EventValues.Count) { $EventValues.Add($Event) }
                [pscustomobject]@{
                    navigation = @($NavigationResults)
                    stages = @($StageValues)
                    events = @($EventValues)
                    process_id = $ProcessId
                    process_cpu_ms = $ProcessCpuMs
                    baseline_memory = $BaselineMemory
                    peak_private_bytes_sampled = $PrivatePeak
                    peak_working_set_bytes = $WorkingSetPeak
                }
            } finally {
                if ($null -ne $Process) {
                    try {
                        if (-not $Process.HasExited) { $Process.Kill(); [void]$Process.WaitForExit() }
                    } catch { }
                    $Process.Dispose()
                }
                Remove-Item -LiteralPath $ErrorPath -Force -ErrorAction SilentlyContinue
            }
        }

        $StageNames = @($Samples | ForEach-Object { $_.stages | ForEach-Object stage } | Sort-Object -Unique)
        $StageSummary = foreach ($Name in $StageNames) {
            $Times = @($Samples | ForEach-Object {
                $_.stages | Where-Object stage -eq $Name | Select-Object -ExpandProperty ms
            } | Sort-Object)
            if ($Times.Count -gt 0) {
                [pscustomobject]@{
                    stage = $Name
                    samples = $Times.Count
                    median_ms = Get-Percentile $Times 0.50
                    p95_ms = Get-Percentile $Times 0.95
                }
            }
        }
        $VisibleTimes = @($Samples | ForEach-Object { $_.navigation | ForEach-Object first_visible_ms } | Sort-Object)
        $PrivatePeaks = @($Samples | ForEach-Object peak_private_bytes_sampled | Sort-Object)
        $WorkingSetPeaks = @($Samples | ForEach-Object peak_working_set_bytes | Sort-Object)
        $CpuTimes = @($Samples | ForEach-Object process_cpu_ms | Sort-Object)
        $BaselinePrivate = @($Samples | ForEach-Object { $_.baseline_memory.private_bytes })
        $LastNavigationPrivate = @($Samples | ForEach-Object { $_.navigation[-1].private_bytes })
        $BaselineHandles = @($Samples | ForEach-Object { $_.baseline_memory.handle_count })
        $LastNavigationHandles = @($Samples | ForEach-Object { $_.navigation[-1].handle_count })
        $BaselineThreads = @($Samples | ForEach-Object { $_.baseline_memory.thread_count })
        $LastNavigationThreads = @($Samples | ForEach-Object { $_.navigation[-1].thread_count })
        [pscustomobject]@{
            path = $Target.FullName
            mode = $Mode
            iterations = $Iterations
            navigations_per_iteration = $Navigations
            first_visible_median_ms = Get-Percentile $VisibleTimes 0.50
            first_visible_p95_ms = Get-Percentile $VisibleTimes 0.95
            peak_private_median_bytes = Get-Percentile $PrivatePeaks 0.50
            peak_private_p95_bytes = Get-Percentile $PrivatePeaks 0.95
            peak_working_set_median_bytes = Get-Percentile $WorkingSetPeaks 0.50
            peak_working_set_p95_bytes = Get-Percentile $WorkingSetPeaks 0.95
            process_cpu_ms_median = Get-Percentile $CpuTimes 0.50
            process_cpu_ms_p95 = Get-Percentile $CpuTimes 0.95
            baseline_private_bytes_median = Get-Percentile $BaselinePrivate 0.50
            last_navigation_private_bytes_median = Get-Percentile $LastNavigationPrivate 0.50
            baseline_handle_count_median = Get-Percentile $BaselineHandles 0.50
            last_navigation_handle_count_median = Get-Percentile $LastNavigationHandles 0.50
            baseline_thread_count_median = Get-Percentile $BaselineThreads 0.50
            last_navigation_thread_count_median = Get-Percentile $LastNavigationThreads 0.50
            stages = @($StageSummary)
            samples = @($Samples)
        }
    }
} finally {
    if ($null -eq $PreviousPerf) { Remove-Item Env:\KGEN_PERF -ErrorAction SilentlyContinue }
    else { $env:KGEN_PERF = $PreviousPerf }
}

$Report = [pscustomobject]@{
    generated_utc = [DateTime]::UtcNow.ToString('o')
    executable = $Executable
    mode = $Mode
    iterations = $Iterations
    navigations_per_iteration = $Navigations
    note = 'Cada muestra inicia una instancia nueva; la cache del sistema operativo permanece activa. La memoria privada se sondea durante la ejecucion; los valores de inicio y final son muestras, no contadores de pico del sistema.'
    results = @($Results)
}
$Report | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $OutputPath -Encoding UTF8
foreach ($Result in $Results) {
    Write-Output $Result.path
    $Result | Select-Object mode, iterations, navigations_per_iteration, first_visible_median_ms, first_visible_p95_ms, process_cpu_ms_median, process_cpu_ms_p95, baseline_private_bytes_median, last_navigation_private_bytes_median, peak_private_median_bytes, peak_private_p95_bytes, baseline_handle_count_median, last_navigation_handle_count_median, baseline_thread_count_median, last_navigation_thread_count_median, peak_working_set_median_bytes, peak_working_set_p95_bytes | Format-List
    $Result.stages | Format-Table stage, samples, median_ms, p95_ms -AutoSize
}
Write-Output "Informe: $OutputPath"
