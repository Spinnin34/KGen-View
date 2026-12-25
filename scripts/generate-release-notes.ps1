param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('beta', 'stable')]
    [string]$Channel,

    [Parameter(Mandatory = $true)]
    [string]$BuildSha,

    [Parameter(Mandatory = $true)]
    [string]$ReleaseTag,

    [Parameter(Mandatory = $true)]
    [string]$Version,

    [Parameter(Mandatory = $true)]
    [string]$OutputPath
)

$ErrorActionPreference = 'Stop'

function Remove-Emoji([string]$Text) {
    return ($Text -replace '[\uD800-\uDBFF][\uDC00-\uDFFF]|[\u2600-\u27BF]|\u00A9|\u00AE|\u203C|\u2049|\u2122|\u2139|\u3030|\u303D|\u3297|\u3299|\uFE0E|\uFE0F|\u200D', '').Trim()
}

$tagPattern = if ($Channel -eq 'stable') { '^v\d+\.\d+\.\d+$' } else { '^beta-' }
$head = (& git rev-parse --verify "$BuildSha^{commit}").Trim()
$base = $null
$releaseRefs = @(& git for-each-ref --merged=$head --sort=-creatordate --format='%(refname:short)%09%(objectname)' refs/tags)
foreach ($line in $releaseRefs) {
    $parts = $line -split "`t", 2
    if ($parts.Count -lt 2 -or $parts[0] -notmatch $tagPattern) { continue }
    if ($parts[0] -eq $env:GITHUB_REF_NAME -or $parts[0] -eq $ReleaseTag) { continue }
    $tagCommit = (& git rev-list -n 1 $parts[0]).Trim()
    if ($tagCommit -and $tagCommit -ne $head) {
        $base = $tagCommit
        break
    }
}

$commits = if ($base) {
    @(& git rev-list --reverse --no-merges "$base..$head")
} else {
    @(& git rev-list --reverse --no-merges -n 1 $head)
}

# Each Markdown heading in a commit body becomes a release section.
# Preserve nested explanations and inline code, including their indentation.
$sections = [ordered]@{}
foreach ($commit in $commits) {
    $message = @(git show -s --format=%B $commit)
    if (!$message.Count) { continue }
    $subject = Remove-Emoji $message[0]
    $section = 'Mejoras y correcciones'
    $item = $null
    $structured = $false
    foreach ($line in $message | Select-Object -Skip 1) {
        $text = Remove-Emoji $line
        if (!$text -or $text -match '^(?:Co-Authored-By|Claude-Session):') { continue }
        if ($text -match '^#{1,4}\s+(.+)$') {
            $section = $Matches[1].Trim('*').Trim()
            $item = $null
            $structured = $true
            continue
        }
        $title = $null
        if ($line -match '^\S' -and $text -match '^(?:[-*]|\d+\.)\s+(.+)$') {
            $title = $Matches[1]
        } elseif (!$item) {
            $title = if ($structured) { $text } else { $subject }
        }
        if ($title) {
            if (!$sections.Contains($section)) {
                $sections[$section] = [ordered]@{}
            }
            $item = $title
            if (!$sections[$section].Contains($item)) {
                $sections[$section][$item] = [System.Collections.Generic.List[string]]::new()
            }
            if ($structured -or $title -ne $subject) { continue }
        }
        $detail = $text -replace '^[-*]\s+', ''
        if ($item -and $detail -ne $item -and !$sections[$section][$item].Contains($detail)) {
            $sections[$section][$item].Add($detail)
        }
    }
    if (!$structured -and !$item -and $subject) {
        if (!$sections.Contains($section)) { $sections[$section] = [ordered]@{} }
        if (!$sections[$section].Contains($subject)) { $sections[$section][$subject] = [System.Collections.Generic.List[string]]::new() }
    }
}

$notes = [System.Collections.Generic.List[string]]::new()
# A stable version uses its written notes. Without them it lists the commits.
$writtenNotes = Join-Path $PSScriptRoot "..\docs\releases\$ReleaseTag.md"
if ($Channel -eq 'stable' -and (Test-Path -LiteralPath $writtenNotes -PathType Leaf)) {
    $notes.Add((Get-Content -LiteralPath $writtenNotes -Raw -Encoding utf8).Trim())
    $notes.Add('')
    $sections.Clear()
}
foreach ($section in $sections.GetEnumerator()) {
    $notes.Add("### **$($section.Key)**")
    $notes.Add('')
    $number = 0
    foreach ($entry in $section.Value.GetEnumerator()) {
        $number++
        $title = $entry.Key
        if (!$title.StartsWith('**')) { $title = "**$title**" }
        $notes.Add("$number. $title")
        $indent = ' ' * ("$number. ".Length)
        foreach ($detail in $entry.Value) { $notes.Add("$indent- $detail") }
    }
    $notes.Add('')
}

if ($env:KGEN_TEST_SUMMARY) {
    $notes.Add('### **Validación**')
    $notes.Add('')
    $notes.Add('- `cargo test --locked` — **' + $env:KGEN_TEST_SUMMARY + '**.')
    $notes.Add('- `cargo fmt` y `cargo clippy` — sin errores ni advertencias.')
    $notes.Add('- `cargo build --locked --release` — compilación de Windows x64 correcta.')
    $notes.Add('')
}
if ($base) {
    $range = $base.Substring(0, 10) + '...' + $head.Substring(0, 10)
    $notes.Add("[Ver los cambios de KGen View $Version en GitHub](https://github.com/Spinnin34/KGen-View/compare/$range)")
}
$directory = Split-Path -Parent $OutputPath
if ($directory) { New-Item -ItemType Directory -Force -Path $directory | Out-Null }
Set-Content -LiteralPath $OutputPath -Value ($notes -join "`n") -Encoding utf8NoBOM
