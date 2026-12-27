#Requires -Version 7
param([string] $Tag)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'cargo metadata failed' }
    $version = ($metadata.packages | Where-Object name -eq 'lyrlet').version
    if ($version -notmatch '^\d+\.\d+\.\d+$' -or ($Tag -and $Tag -cne "v$version")) {
        throw "仅支持 v主版本.次版本.修订号，标签 $Tag 必须与 Cargo.toml 的 v$version 一致。"
    }

    # 优先使用人工撰写的版本说明，缺少对应条目时从提交标题生成。
    $log = Get-Content CHANGELOG.md -Raw -Encoding utf8
    # 手动预览可在版本号更新前查看草稿。正式标签只匹配自己的版本。
    $headings = if ($Tag) { $version } else { '未发布', $version }
    foreach ($heading in $headings) {
        $escaped = [regex]::Escape($heading)
        $entry = [regex]::Match($log, "(?ms)^## \[$escaped\][^\n]*\n(.*?)(?=^## |\z)")
        $notes = $entry.Groups[1].Value.Trim()
        if ($notes) { break }
    }
    if (!$notes) {
        $previous = git tag --merged HEAD --sort=-version:refname |
            Where-Object { $_ -cmatch '^v\d+\.\d+\.\d+$' -and [version]$_.Substring(1) -lt [version]$version } |
            Select-Object -First 1
        $range = if ($previous) { "$previous..HEAD" } else { 'HEAD' }
        $groups = [ordered]@{ '新增' = @(); '修复' = @(); '性能优化' = @(); '其他变更' = @() }
        foreach ($subject in (git -c i18n.logOutputEncoding=utf-8 log --no-merges --format=%s $range)) {
            if ($subject -match '^chore\(release\):') { continue }
            $section = switch -Regex ($subject) {
                '^feat(\(.+?\))?!?:' { '新增' }
                '^fix(\(.+?\))?!?:'  { '修复' }
                '^perf(\(.+?\))?!?:' { '性能优化' }
                default { '其他变更' }
            }
            $title = $subject -replace '^[a-z]+(\(.+?\))?!?:\s*', ''
            $groups[$section] += "- $title"
        }
        $sections = foreach ($name in $groups.Keys) {
            if ($groups[$name]) { "### $name`n`n" + ($groups[$name] -join "`n") }
        }
        $notes = $sections -join "`n`n"
    }
    if (!$notes) { throw '没有可发布的更新记录，请补充 CHANGELOG.md。' }
    New-Item -ItemType Directory -Force target | Out-Null
    Set-Content target/release-notes.md $notes -Encoding utf8NoBOM
    if ($env:GITHUB_ENV) { Add-Content $env:GITHUB_ENV "VERSION=$version" }
} finally {
    Pop-Location
}
