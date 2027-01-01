# 从 CHANGELOG.md 里取出一个版本的那一节（不含标题行），发版时当发布说明。预览版取「Unreleased」那一节里
# 上一个预览版（版本号可以不同）以后新加的条目。
#
# 用法：pwsh tools/release-notes.ps1 1.8.0，加 -Chinese 取 CHANGELOG.zh-CN.md 里同样的那几条
param([Parameter(Mandatory)] [string] $Version, [switch] $Chinese)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$root = Split-Path $PSScriptRoot -Parent

# 更新记录 $Lines 里「## $Title」那一节的各行；没有这一节是空的
function Get-Section([string[]] $Lines, [string] $Title) {
    $start = [array]::IndexOf($Lines, "## $Title")
    # 旧预览版的标签使用中文标题。
    if ($start -lt 0 -and $Title -eq 'Unreleased') { $start = [array]::IndexOf($Lines, '## 未发布') }
    if ($start -lt 0) { return }
    for ($i = $start + 1; $i -lt $Lines.Count -and -not $Lines[$i].StartsWith('## '); $i++) { $Lines[$i] }
}

$lines = Get-Content -Encoding utf8 (Join-Path $root 'CHANGELOG.md')
$preview = $Version.Contains('-')
$title = $preview ? 'Unreleased' : $Version
$section = @(Get-Section $lines $title)
if (-not ($section -match '\S')) { throw "CHANGELOG.md 里没有「## $title」这一节" }
# 中文的逐条对应：第几条就是第几条，按条换过去
$pairs = @{}
if ($Chinese) {
    $zh = @(Get-Section (Get-Content -Encoding utf8 (Join-Path $root 'CHANGELOG.zh-CN.md')) ($preview ? '未发布' : $Version))
    $marks = { $_.StartsWith('- ') -or $_.StartsWith('### ') }
    $from, $to = @($section | Where-Object $marks), @($zh | Where-Object $marks)
    if ($from.Count -ne $to.Count) { throw "CHANGELOG.zh-CN.md 的「$title」有 $($to.Count) 条，英文有 $($from.Count) 条" }
    for ($i = 0; $i -lt $from.Count; $i++) { $pairs[$from[$i]] = $to[$i] }
}
if ($preview) {
    # 上一个预览版：预览版的标签照版本号排，这个前面的那一个（这个的标签可能还没打）
    $tags = @(git -C $root tag --list 'v*-*' --sort=version:refname)
    $here = [array]::IndexOf($tags, "v$Version")
    if ($here -ge 0) { $tags = @($tags | Select-Object -First $here) }
    if ($tags) {
        $old = @(Get-Section (git -C $root show "$($tags[-1]):CHANGELOG.md") $title)
        # 只剩标题、下面没有新条目的小节不留
        $new = @($section | Where-Object { -not $_ -or $_.StartsWith('### ') -or $_ -notin $old })
        $section = @()
        $heading = ''
        foreach ($line in $new) {
            if ($line.StartsWith('### ')) { $heading = $line; continue }
            if (-not $line) { continue }
            if ($heading) { $section += @('', $heading, ''); $heading = '' }
            $section += $line
        }
        if (-not $section) {
            $section = @('- Bug fixes and improvements.')
            $pairs[$section[0]] = '- 修复问题，改进体验'
        }
    }
}
if ($Chinese) { $section = @($section | ForEach-Object { $pairs[$_] ?? $_ }) }
($section -join "`n").Trim()
