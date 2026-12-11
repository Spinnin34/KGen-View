$ErrorActionPreference = 'Stop'
$ProjectRoot = Split-Path -Parent $PSScriptRoot
$Version = '8179'
$ArchiveHash = '836A77C9053F624839C66010CDDEA7B675628A36B8831D2330178BB169D241B6'
$Cache = Join-Path $ProjectRoot 'target\pdfium-deps'
$ArchiveName = "pdfium-win-x64-$Version.tgz"
$DownloadUrl = "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F$Version/pdfium-win-x64.tgz"
New-Item -ItemType Directory -Path $Cache -Force | Out-Null
$Runtime = Join-Path $Cache 'pdfium'

$ArchivePath = Join-Path $Cache $ArchiveName
if (-not (Test-Path -LiteralPath $ArchivePath -PathType Leaf)) {
    $Partial = Join-Path $Cache "$ArchiveName.$([Guid]::NewGuid()).download"
    try {
        & curl.exe --fail --location --proto '=https' --proto-redir '=https' --retry 3 --max-time 240 --silent --show-error --output $Partial $DownloadUrl
        if ($LASTEXITCODE -ne 0) { throw 'Could not download the pinned PDFium runtime.' }
        if ((Get-FileHash -LiteralPath $Partial -Algorithm SHA256).Hash -ne $ArchiveHash) {
            throw 'The PDFium runtime SHA-256 does not match the pinned release artifact.'
        }
        Move-Item -LiteralPath $Partial -Destination $ArchivePath
    } finally {
        if (Test-Path -LiteralPath $Partial) { Remove-Item -LiteralPath $Partial }
    }
}
if ((Get-FileHash -LiteralPath $ArchivePath -Algorithm SHA256).Hash -ne $ArchiveHash) {
    throw 'The cached PDFium runtime SHA-256 does not match the pinned release artifact.'
}
if ((Test-Path -LiteralPath (Join-Path $Runtime 'pdfium.dll') -PathType Leaf) -and
    (Test-Path -LiteralPath (Join-Path $Runtime 'LICENSE') -PathType Leaf) -and
    (Test-Path -LiteralPath (Join-Path $Runtime 'licenses') -PathType Container)) {
    Write-Output $Runtime
    return
}
if (Test-Path -LiteralPath $Runtime) {
    $ResolvedCache = [IO.Path]::GetFullPath($Cache).TrimEnd([IO.Path]::DirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar
    $ResolvedRuntime = [IO.Path]::GetFullPath($Runtime)
    if (-not $ResolvedRuntime.StartsWith($ResolvedCache, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'The PDFium runtime path is outside the build cache.'
    }
    Remove-Item -LiteralPath $ResolvedRuntime -Recurse -Force
}

$Stage = Join-Path $Cache "staging-$([Guid]::NewGuid())"
$StagedRuntime = Join-Path $Stage 'pdfium'
New-Item -ItemType Directory -Path $StagedRuntime -Force | Out-Null
try {
    & tar.exe -xzf $ArchivePath -C $Stage
    if ($LASTEXITCODE -ne 0) { throw 'Could not extract the pinned PDFium runtime archive.' }
    $Extracted = Join-Path $Stage 'bin\pdfium.dll'
    if (-not (Test-Path -LiteralPath $Extracted -PathType Leaf)) { throw 'The PDFium archive does not contain bin/pdfium.dll.' }
    Copy-Item -LiteralPath $Extracted -Destination (Join-Path $StagedRuntime 'pdfium.dll')
    Copy-Item -LiteralPath (Join-Path $Stage 'LICENSE') -Destination (Join-Path $StagedRuntime 'LICENSE')
    Copy-Item -LiteralPath (Join-Path $Stage 'licenses') -Destination (Join-Path $StagedRuntime 'licenses') -Recurse
    @"
PDFium Windows x64 runtime, API $Version
Source: $DownloadUrl
Archive SHA-256: $ArchiveHash
The unmodified upstream license and third-party notices are included in LICENSE and licenses/.
"@ | Set-Content -LiteralPath (Join-Path $StagedRuntime 'THIRD-PARTY.txt') -Encoding UTF8
    Move-Item -LiteralPath $StagedRuntime -Destination $Runtime
    Write-Output $Runtime
} finally {
    $ResolvedCache = [IO.Path]::GetFullPath($Cache).TrimEnd([IO.Path]::DirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar
    $ResolvedStage = [IO.Path]::GetFullPath($Stage)
    if ($ResolvedStage.StartsWith($ResolvedCache, [StringComparison]::OrdinalIgnoreCase) -and (Test-Path -LiteralPath $ResolvedStage)) {
        Remove-Item -LiteralPath $ResolvedStage -Recurse -Force
    }
}
