# 从 CHANGELOG.md 里取出一个版本的那一节（不含标题行），发版时当发布说明。预览版（2.25.0-preview.3）取「未发布」那一节里
# 上一个预览版以后新加的条目。
#
# 用法：pwsh tools/release-notes.ps1 1.8.0
param([Parameter(Mandatory)] [string] $Version)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

# 更新记录 $Lines 里「## $Title」那一节的各行；没有这一节是空的
function Get-Section([string[]] $Lines, [string] $Title) {
    $start = [array]::IndexOf($Lines, "## $Title")
    if ($start -lt 0) { return }
    for ($i = $start + 1; $i -lt $Lines.Count -and -not $Lines[$i].StartsWith('## '); $i++) { $Lines[$i] }
}

$lines = Get-Content -Encoding utf8 (Join-Path $root 'CHANGELOG.md')
$preview = $Version -match '^(.+-\D*)(\d+)$'
$title = $preview ? '未发布' : $Version
$section = @(Get-Section $lines $title)
if (-not ($section -match '\S')) { throw "CHANGELOG.md 里没有「## $title」这一节" }
if ($preview) {
    $stem, $number = $Matches[1], [int] $Matches[2]
    # 上一个预览版：标签里号码比这个小的最大的一个
    $last = git -C $root tag --list "v$stem*" | ForEach-Object { [int] ($_ -replace '^.*\D', '') } |
        Where-Object { $_ -lt $number } | Sort-Object | Select-Object -Last 1
    if ($last) {
        [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
        $old = @(Get-Section (git -C $root show "v$stem${last}:CHANGELOG.md") '未发布')
        $section = @($section | Where-Object { $_ -notin $old })
        if (-not ($section -match '\S')) { $section = @('- 修正和改进') }
    }
}
($section -join "`n").Trim()
