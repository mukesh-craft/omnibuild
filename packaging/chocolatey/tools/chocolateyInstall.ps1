$ErrorActionPreference = 'Stop'

if (-not [Environment]::Is64BitOperatingSystem) {
  throw 'OmniBuild requires 64-bit Windows.'
}

$toolsDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
$packageName = 'omnibuild'
$url64 = 'https://github.com/mukesh-craft/omnibuild/releases/download/v0.1.2/omnibuild-0.1.2-windows-x86_64.zip'
$checksum64 = '222099465FD66E5CED9446B10BF28F3C174C1DB69C4982EAA402CDAA48C19B6B'
$urlArm64 = 'https://github.com/mukesh-craft/omnibuild/releases/download/v0.1.2/omnibuild-0.1.2-windows-arm64.zip'
$checksumArm64 = '7327D94CF6579F109351454DE7C508821A5DC86774BD4FE2DADB136EEAD3C80B'
$isArm64 = $env:PROCESSOR_ARCHITECTURE -eq 'ARM64'
if ($isArm64 -and $checksumArm64 -notmatch '^REPLACE_') {
  $url64 = $urlArm64
  $checksum64 = $checksumArm64
} elseif ($isArm64) {
  throw 'Windows ARM64 asset is not published for this version yet.'
}

Install-ChocolateyZipPackage `
  -PackageName $packageName `
  -Url $url64 `
  -UnzipLocation $toolsDir `
  -Checksum $checksum64 `
  -ChecksumType 'sha256' `
  -Url64bit $url64 `
  -Checksum64 $checksum64 `
  -ChecksumType64 'sha256'

Install-BinFile -Name 'omnibuild' -Path (Join-Path $toolsDir 'omnibuild.exe')
