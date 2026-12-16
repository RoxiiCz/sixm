[CmdletBinding()]
param([Parameter(Mandatory)][string]$ClientDll, [Parameter(Mandatory)][string]$HostDll)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$expected = (Get-Content -LiteralPath (Join-Path $root 'apps/sixm-launcher/host.sha256') -Raw).Trim()
if ((Get-FileHash -LiteralPath $HostDll -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expected) { throw 'Host SHA256 mismatch.' }
$header = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $ClientDll).Path)
if ($header.Length -lt 2 -or $header[0] -ne 77 -or $header[1] -ne 90) { throw 'Client must be a Windows DLL.' }
& python (Join-Path $root 'tools/verify_client_host.py') $ClientDll $HostDll (Join-Path $root 'apps/sixm-launcher/host.sha256')
if ($LASTEXITCODE) { throw 'Client helper verification failed.' }
$dist = Join-Path $root 'dist'
$null = New-Item -ItemType Directory -Force -Path $dist
$zip = Join-Path $dist 'sixm-mod-p11.zip'
if (Test-Path -LiteralPath $zip) { throw 'Mod ZIP already exists; move it aside before packaging.' }
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Create)
try {
    $files = @{
        'sixm.dll' = (Resolve-Path -LiteralPath $ClientDll).Path
        'sixm_host.dll' = (Resolve-Path -LiteralPath $HostDll).Path
        'README.txt' = (Join-Path $root 'mods/sixm/INSTALL.txt')
        'RNNOISE-LICENSE.txt' = (Join-Path $root 'mods/sixm/RNNOISE-LICENSE.txt')
        'LICENSE.txt' = (Join-Path $root 'LICENSE')
        'host-source.json' = (Join-Path $root 'apps/sixm-launcher/host-source.json')
    }
    foreach ($entry in $files.GetEnumerator()) {
        $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $entry.Value, $entry.Key, [IO.Compression.CompressionLevel]::Optimal)
    }
} finally { $archive.Dispose() }
Write-Output $zip
