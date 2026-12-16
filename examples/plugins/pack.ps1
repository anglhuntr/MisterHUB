# Builds the test plugin and packs it as io.misterhub.test.streamDeckPlugin beside this script.
# Add that file in MisterHUB's settings under ... > Plugins.

# cargo reports progress on stderr, which Windows PowerShell can take for an error; check
# its exit code instead.
$here = $PSScriptRoot
$folder = Join-Path $here 'io.misterhub.test.sdPlugin'
$out = Join-Path $here 'io.misterhub.test.streamDeckPlugin'

cargo build --release -p misterhub-test-plugin
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
$exe = Join-Path $target 'release\misterhub-test-plugin.exe'

# Pack the folder with the program in it. Entries are named with / as zip files should be
# (Windows PowerShell's own zipping writes \ instead).
if (Test-Path $out) { Remove-Item $out }
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::Open($out, 'Create')
try {
    $files = Get-ChildItem $folder -Recurse -File | ForEach-Object {
        @{ Path = $_.FullName; Name = 'io.misterhub.test.sdPlugin/' + $_.FullName.Substring($folder.Length + 1).Replace('\', '/') }
    }
    $files += @{ Path = $exe; Name = 'io.misterhub.test.sdPlugin/bin/misterhub-test-plugin.exe' }
    foreach ($f in $files) {
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $f.Path, $f.Name)
    }
} finally {
    $zip.Dispose()
}
Write-Host "Packed $out"