param(
    [string]$Executable = (Join-Path $PSScriptRoot '..\target\release\kgen-view.exe'),
    [string]$FixtureDirectory = (Join-Path $PSScriptRoot '..\target\performance-fixtures'),
    [string[]]$ImagePath,
    [ValidateRange(1, 100)][int]$Iterations = 30,
    [string]$OutputPath = (Join-Path $PSScriptRoot '..\target\visible-preview-results.json'),
    [ValidateRange(1, 120)][int]$TimeoutSeconds = 30
)
$ErrorActionPreference = 'Stop'
$Executable = (Resolve-Path -LiteralPath $Executable).Path
if ($ImagePath) {
    $Images = @($ImagePath | ForEach-Object { Get-Item -LiteralPath $_ })
} else {
    $FixtureDirectory = (Resolve-Path -LiteralPath $FixtureDirectory).Path
    $Images = @(Get-ChildItem -LiteralPath $FixtureDirectory -File |
        Where-Object { $_.Extension -in '.jpg', '.jpeg', '.png' } |
        Sort-Object Name)
}
if (-not $Images) { throw 'No hay imagenes JPEG o PNG para medir.' }

$PreviousPerf = $env:KGEN_PERF
$env:KGEN_PERF = '1'
try {
    $Results = foreach ($Image in $Images) {
        $Samples = for ($SampleIndex = 0; $SampleIndex -lt $Iterations; $SampleIndex++) {
            $ErrorPath = Join-Path ([IO.Path]::GetTempPath()) ("kgen-view-perf-{0}.log" -f [guid]::NewGuid().ToString('N'))
            $Process = $null
            $Stages = [Collections.Generic.List[object]]::new()
            $SeenMatches = 0
            $Deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
            $Ready = $false
            try {
                $Process = Start-Process -FilePath $Executable `
                    -ArgumentList ('"' + $Image.FullName + '"') `
                    -PassThru -WindowStyle Normal -RedirectStandardError $ErrorPath

                while ([DateTime]::UtcNow -lt $Deadline) {
                    try {
                        $Log = [string](Get-Content -LiteralPath $ErrorPath -Raw -ErrorAction Stop)
                    } catch {
                        $Log = ''
                    }
                    $StageMatches = [regex]::Matches($Log, 'KGEN_PERF stage=([a-z0-9_]+) ms=([0-9.]+)')
                    for ($MatchIndex = $SeenMatches; $MatchIndex -lt $StageMatches.Count; $MatchIndex++) {
                        $Match = $StageMatches[$MatchIndex]
                        $Stages.Add([pscustomobject]@{
                            stage = $Match.Groups[1].Value
                            ms = [double]$Match.Groups[2].Value
                        })
                        if ($Match.Groups[1].Value -eq 'final_preview_ready') { $Ready = $true }
                    }
                    $SeenMatches = $StageMatches.Count
                    if ($Ready -or $Process.HasExited) { break }
                    Start-Sleep -Milliseconds 25
                }
                if (-not $Ready) {
                    try { $Log = [string](Get-Content -LiteralPath $ErrorPath -Raw -ErrorAction Stop) } catch { $Log = '' }
                    $ExitCode = if ($Process.HasExited) { $Process.ExitCode } else { 'still running' }
                    throw "No se recibio final_preview_ready para $($Image.FullName); exit=$ExitCode; stderr=$Log"
                }

                [void]$Process.CloseMainWindow()
                if (-not $Process.WaitForExit(5000)) {
                    $Process.Kill()
                    [void]$Process.WaitForExit()
                }
                try { $Log = [string](Get-Content -LiteralPath $ErrorPath -Raw -ErrorAction Stop) } catch { $Log = '' }
                $StageMatches = [regex]::Matches($Log, 'KGEN_PERF stage=([a-z0-9_]+) ms=([0-9.]+)')
                for ($MatchIndex = $SeenMatches; $MatchIndex -lt $StageMatches.Count; $MatchIndex++) {
                    $Match = $StageMatches[$MatchIndex]
                    $Stages.Add([pscustomobject]@{
                        stage = $Match.Groups[1].Value
                        ms = [double]$Match.Groups[2].Value
                    })
                }
                [pscustomobject]@{ stages = @($Stages) }
            } finally {
                if ($null -ne $Process) {
                    try {
                        if (-not $Process.HasExited) {
                            $Process.Kill()
                            [void]$Process.WaitForExit()
                        }
                    } catch { }
                    $Process.Dispose()
                }
                Remove-Item -LiteralPath $ErrorPath -Force -ErrorAction SilentlyContinue
            }
        }

        $StageNames = @($Samples | ForEach-Object { $_.stages | ForEach-Object stage } | Sort-Object -Unique)
        $Summary = foreach ($Name in $StageNames) {
            $Times = @($Samples | ForEach-Object {
                $_.stages | Where-Object stage -eq $Name | Select-Object -ExpandProperty ms
            } | Sort-Object)
            if ($Times.Count -gt 0) {
                [pscustomobject]@{
                    stage = $Name
                    samples = $Times.Count
                    median_ms = $Times[[Math]::Floor($Times.Count / 2)]
                    p95_ms = $Times[[Math]::Max(0, [Math]::Ceiling($Times.Count * 0.95) - 1)]
                }
            }
        }
        [pscustomobject]@{
            image = $Image.FullName
            iterations = $Iterations
            stages = @($Summary)
            samples = @($Samples)
        }
    }
} finally {
    if ($null -eq $PreviousPerf) {
        Remove-Item Env:\KGEN_PERF -ErrorAction SilentlyContinue
    } else {
        $env:KGEN_PERF = $PreviousPerf
    }
}

$Report = [pscustomobject]@{
    generated_utc = [DateTime]::UtcNow.ToString('o')
    executable = $Executable
    iterations = $Iterations
    note = 'Cada muestra inicia una instancia nueva; los tiempos empiezan al encolar la carga, despues de crear la ventana. La cache del sistema operativo permanece activa.'
    results = @($Results)
}
$Report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $OutputPath -Encoding UTF8
foreach ($Result in $Results) {
    Write-Output $Result.image
    $Result.stages | Format-Table stage, samples, median_ms, p95_ms -AutoSize
}
Write-Output "Informe: $OutputPath"
