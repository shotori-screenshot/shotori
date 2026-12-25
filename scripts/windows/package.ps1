[CmdletBinding()]
param([string]$Tag = '')

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Push-Location (Join-Path $PSScriptRoot '..\..')
try {
    $json = cargo metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE) { throw 'Cargo metadata failed' }
    $metadata = $json | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -eq shotori).version
    if ($version -notmatch '^(\d+)\.(\d+)\.(\d+)$' -or
        [int]$Matches[1] -gt 255 -or [int]$Matches[2] -gt 255 -or [int]$Matches[3] -gt 65535) {
        throw "Invalid MSI version: $version"
    }
    if ($Tag -and $Tag -cne "v$version") { throw "Expected tag v$version, got $Tag" }
    $target = $metadata.target_directory
    $base = "Shotori-$version-windows-x64"
    $out = Join-Path $target 'windows'
    $work = Join-Path $target ("windows-build-" + [guid]::NewGuid().ToString())
    $payload = Join-Path $work $base
    New-Item -ItemType Directory -Path $payload -Force | Out-Null
    New-Item -ItemType Directory -Path $out -Force | Out-Null

    $rc = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\rc.exe" |
        Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
    if (!$rc) { throw 'Install the Windows SDK with rc.exe and fxc.exe' }
    $resource = "$work\shotori.res"
    $template = Get-Content -Raw scripts/windows/shotori.rc
    $template.Replace('SHOTORI_VERSION_TEXT', """$version""").Replace('SHOTORI_VERSION', $version.Replace('.', ',') + ',0') |
        Set-Content -Encoding ascii "$work\shotori.rc"
    & $rc.FullName /nologo /fo $resource "$work\shotori.rc"
    if ($LASTEXITCODE) { throw 'Windows resource compilation failed' }

    $triple = 'x86_64-pc-windows-msvc'
    if ((rustc -vV) -notcontains "host: $triple") { throw "Use the $triple toolchain" }
    cargo rustc --locked --release -p shotori --bin shotori -- -C "link-arg=$resource"
    if ($LASTEXITCODE) { throw 'Shotori build failed' }
    Copy-Item "$target\release\shotori.exe" $payload
    rustc --edition 2024 -O -C "link-arg=$resource" -C target-feature=+crt-static scripts/windows/launcher.rs -o "$work\ShotoriLauncher.exe"
    if ($LASTEXITCODE) { throw 'Launcher build failed' }
    Copy-Item "$work\ShotoriLauncher.exe" $payload
    Copy-Item LICENSE "$payload\LICENSE.txt"
    Copy-Item assets/icons/lucide/LICENSE "$payload\Lucide-LICENSE.txt"
    Copy-Item assets/DejaVuSans-LICENSE.txt,assets/Rubik-OFL.txt $payload
    $crt = Get-ChildItem "$env:ProgramFiles\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" -Directory |
        Where-Object { $_.Parent.Parent.Name -as [version] } |
        Sort-Object { [version]$_.Parent.Parent.Name } -Descending | Select-Object -First 1
    if (!$crt) { throw 'Install the Visual Studio x64 C++ redistributable files' }
    foreach ($dll in 'vcruntime140.dll','vcruntime140_1.dll') {
        Copy-Item (Join-Path $crt.FullName $dll) $payload
    }

    $wix = Join-Path $work 'wix'
    $archive = Join-Path $target 'wix314.zip'
    if (!(Test-Path $archive)) {
        Invoke-WebRequest -UseBasicParsing -Uri 'https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314-binaries.zip' -OutFile "$work\download.zip"
        Move-Item "$work\download.zip" $archive
    }
    if ((Get-FileHash $archive).Hash -ne '6AC824E1642D6F7277D0ED7EA09411A508F6116BA6FAE0AA5F2C7DAA2FF43D31') {
        throw "WiX checksum mismatch: $archive"
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($archive, $wix)
    & "$wix\candle.exe" -nologo -arch x64 "-dVersion=$version" "-dPayload=$payload" -out "$work\shotori.wixobj" scripts/windows/shotori.wxs
    if ($LASTEXITCODE) { throw 'WiX compilation failed' }
    # ICE91 assumes a dual-scope package. This MSI only supports per-user installs.
    & "$wix\light.exe" -nologo -sice:ICE91 -out "$work\$base.msi" "$work\shotori.wixobj"
    if ($LASTEXITCODE) { throw 'WiX linking failed' }
    [IO.Compression.ZipFile]::CreateFromDirectory($payload, "$work\$base.zip", 'Optimal', $true)
    [IO.Compression.ZipFile]::ExtractToDirectory("$work\$base.zip", "$work\check")
    # Dark extracts cabinet files by MSI identifier, so compare their contents.
    & "$wix\dark.exe" -nologo -x "$work\msi" "$work\$base.msi" -o "$work\check.wxs"
    if ($LASTEXITCODE) { throw 'MSI extraction failed' }
    $zipHashes = Get-ChildItem "$work\check" -Recurse -File | Get-FileHash
    $msiHashes = Get-ChildItem "$work\msi\File" -File | Get-FileHash
    if (Compare-Object $zipHashes.Hash $msiHashes.Hash) { throw 'ZIP and MSI contents differ' }
    $exe = "$work\check\$base\shotori.exe"
    $reported = & $exe --version
    if ($LASTEXITCODE -or $reported -ne "shotori $version" -or (Get-Item $exe).VersionInfo.ProductVersion -ne $version) {
        throw "Packaged executable failed version check: $reported"
    }
    foreach ($name in "$base.zip", "$base.msi") {
        $hash = (Get-FileHash "$work\$name").Hash.ToLowerInvariant()
        [IO.File]::WriteAllText("$work\$name.sha256", "$hash  $name" + [char]10)
        Copy-Item "$work\$name","$work\$name.sha256" $out -Force
        Write-Host "$out\$name"
    }
    if ((Resolve-Path -LiteralPath $work).Path -eq $work -and (Split-Path $work) -eq $target) {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
} finally {
    Pop-Location
}
