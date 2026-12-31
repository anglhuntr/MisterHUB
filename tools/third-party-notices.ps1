<#
.SYNOPSIS
  Writes THIRD-PARTY-NOTICES.txt: the licence of every crate built into MisterHUB.exe, as
  their licences ask when the program is passed on.

.EXAMPLE
  ./tools/third-party-notices.ps1 -Out target/release/THIRD-PARTY-NOTICES.txt

  Uses `cargo metadata` and the crates' own LICENSE files in Cargo's download folder, so run it
  after a build. Only normal dependencies count: build and test tools aren't shipped.
#>
param(
    [Parameter(Mandatory)] [string] $Out,
    [string] $Target = 'x86_64-pc-windows-msvc',
    [string] $Root = 'misterhubd'
)
$ErrorActionPreference = 'Stop'

$json = cargo metadata --format-version 1 --locked --filter-platform $Target --manifest-path (Join-Path (Split-Path $PSScriptRoot -Parent) 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
$meta = $json | ConvertFrom-Json
$packages = @{}
foreach ($p in $meta.packages) { $packages[$p.id] = $p }
$nodes = @{}
foreach ($n in $meta.resolve.nodes) { $nodes[$n.id] = $n }
$workspace = @{}
foreach ($id in $meta.workspace_members) { $workspace[$id] = $true }

# Everything reachable from misterhubd through normal (not build or dev) dependencies.
$start = ($meta.packages | Where-Object { $_.name -eq $Root -and $workspace.ContainsKey($_.id) }).id
if (-not $start) { throw "no package $Root in the workspace" }
$seen = @{ $start = $true }
$todo = [System.Collections.Generic.Queue[string]]::new()
$todo.Enqueue($start)
while ($todo.Count) {
    $id = $todo.Dequeue()
    foreach ($d in $nodes[$id].deps) {
        $normal = $d.dep_kinds | Where-Object { $null -eq $_.kind }
        if ($normal -and -not $seen.ContainsKey($d.pkg)) {
            $seen[$d.pkg] = $true
            $todo.Enqueue($d.pkg)
        }
    }
}

$crates = $seen.Keys | Where-Object { -not $workspace.ContainsKey($_) } | ForEach-Object { $packages[$_] } |
    Sort-Object name, version
$text = [System.Text.StringBuilder]::new()
[void]$text.AppendLine('MisterHUB includes Tabler Icons (MIT) and the following open-source crates. Their licences follow.')
[void]$text.AppendLine()
foreach ($c in $crates) { [void]$text.AppendLine("  $($c.name) $($c.version)  ($($c.license))") }
# Each licence text once, under the crates that use it (most share the same few texts).
$missing = @()
$texts = [ordered]@{}
foreach ($c in $crates) {
    $dir = Split-Path $c.manifest_path
    $files = Get-ChildItem $dir -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)' } | Sort-Object Name
    if (-not $files) { $missing += "$($c.name) $($c.version) ($($c.license))"; continue }
    foreach ($f in $files) {
        $body = (Get-Content $f.FullName -Raw -Encoding UTF8).Replace("`r`n", "`n").Trim()
        $key = ($body -replace '\s+', ' ').ToLowerInvariant()
        if (-not $texts.Contains($key)) { $texts[$key] = @{ body = $body; users = [System.Collections.Generic.List[string]]::new() } }
        $who = "$($c.name) $($c.version)"
        if (-not $texts[$key].users.Contains($who)) { $texts[$key].users.Add($who) }
    }
}
# The icon pack built into the program isn't a crate.
$icons = Join-Path $PSScriptRoot '../crates/misterhub-daemon/src/icons/tabler/LICENSE'
$texts['tabler icons'] = @{
    body  = (Get-Content $icons -Raw -Encoding UTF8).Replace("`r`n", "`n").Trim()
    users = @('Tabler Icons (the icon pack built into MisterHUB)')
}
foreach ($e in $texts.Values) {
    [void]$text.AppendLine()
    [void]$text.AppendLine(('=' * 78))
    [void]$text.AppendLine("Used by: $($e.users -join ', ')")
    [void]$text.AppendLine(('=' * 78))
    [void]$text.AppendLine()
    [void]$text.AppendLine($e.body)
}
if ($missing) {
    [void]$text.AppendLine()
    [void]$text.AppendLine(('=' * 78))
    [void]$text.AppendLine('These ship no licence file; their licence is the one named:')
    foreach ($m in $missing) { [void]$text.AppendLine("  $m") }
}
$dirOut = Split-Path $Out
if ($dirOut) { New-Item -ItemType Directory -Force $dirOut | Out-Null }
[IO.File]::WriteAllText($Out, $text.ToString().Replace("`r`n", "`n").Replace("`n", "`r`n"), [Text.UTF8Encoding]::new($false))
Write-Host "$($crates.Count) crates written to $Out"
if ($missing) { Write-Host "No licence file (licence named only): $($missing -join ', ')" }
