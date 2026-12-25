# Packs the two programs of a release build for publishing:
#   out\Isle-<version>-windows-x64.zip   the programs, README, LICENSE, CHANGELOG, and the license texts of what they contain
#   out\SHA256SUMS.txt                   the zip's checksum, in the form sha256sum reads
#   out\notes.md                         what CHANGELOG.md says about this version
# usage: pwsh tools\pack-release.ps1     after `cargo build --release --locked -p isle-win`
#
# The release workflow runs this. Never publish what it packs on a PC of your own: programs
# built there carry the names of that PC's folders.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

$version = (Get-Item target\release\isle-app.exe).VersionInfo.ProductVersion
$name = "Isle-$version-windows-x64"
$dir = "out\$name"
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
New-Item -ItemType Directory -Force "$dir\licenses" | Out-Null
Copy-Item target\release\isle-app.exe, target\release\isle.exe, LICENSE, CHANGELOG.md $dir
Copy-Item assets\icons\LICENSE "$dir\licenses\lucide-icons-LICENSE"

# README.md points at files of the repository that the download does not hold (the guides, the
# pictures). In the download's copy those links go to this version's files on GitHub.
$repo = if ($env:GITHUB_REPOSITORY) { "$env:GITHUB_SERVER_URL/$env:GITHUB_REPOSITORY" } else { (git config --get remote.origin.url) -replace '\.git$' }
$readme = [regex]::Replace((Get-Content README.md -Raw -Encoding UTF8), '(!?)\[([^\]]*)\]\(([^)#:\s]+)(#[^)]*)?\)', {
    param($link)
    $picture, $text, $path, $part = $link.Groups[1..4].Value
    if (Test-Path (Join-Path $dir $path)) { return $link.Value }
    if (-not (Test-Path $path)) { throw "README.md links to $path, which is not there" }
    $kind = if ($picture) { 'raw' } else { 'blob' }
    "$picture[$text]($repo/$kind/v$version/$($path -replace '\\', '/')$part)"
})
[IO.File]::WriteAllText("$PWD\$dir\README.md", $readme)

# The license texts of the crates in the programs, from the crates' own packages. (README.md
# lists them by license; a package without a text of its own is named only there.)
$meta = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-gnu | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
$used = @{}
$meta.resolve.nodes | ForEach-Object { $used[$_.id] = $true }
foreach ($package in $meta.packages | Where-Object { $_.source -and $used[$_.id] }) {
    $texts = Get-ChildItem (Split-Path $package.manifest_path) -File | Where-Object Name -Match '^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)'
    foreach ($text in $texts) {
        Copy-Item $text.FullName "$dir\licenses\$($package.name)-$($package.version)-$($text.Name)"
    }
}

Compress-Archive -Path $dir -DestinationPath "out\$name.zip" -Force
$hash = (Get-FileHash "out\$name.zip" -Algorithm SHA256).Hash.ToLower()
# (a line feed and no carriage return, or `sha256sum -c` takes the return for a part of the name)
[IO.File]::WriteAllText("$PWD\out\SHA256SUMS.txt", "$hash  $name.zip`n")

# This version's part of the changelog: from its heading to the next one.
$notes = @()
$found = $false
foreach ($line in Get-Content CHANGELOG.md) {
    if ($line -match '^## ') {
        if ($found) { break }
        $found = $line -match "^## $([regex]::Escape($version))( |$)"
    } elseif ($found) {
        $notes += $line
    }
}
if (-not ($notes -join '').Trim()) { throw "CHANGELOG.md says nothing about $version" }
Set-Content out\notes.md ($notes -join "`n").Trim()

"$name.zip  $((Get-Item "out\$name.zip").Length) bytes  sha256 $hash"
"$((Get-ChildItem "$dir\licenses").Count) license texts"
