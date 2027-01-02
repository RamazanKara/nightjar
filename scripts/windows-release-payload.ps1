# The trusted input is our release build. Never discover signing targets by globbing
# its contents. Review dependency changes against package-windows.ps1 and both ZIPs.
function Test-NetworkPayload([string]$Arch) {
    $env:RUBYLIGHT_NETWORK_SDKS -eq '1' -or ($Arch -eq 'x86_64' -and $env:RUBYLIGHT_NETWORK_X64 -eq '1')
}

# Check the incoming build before signing. Authenticode changes the DLL digest,
# so preserve the original digest and bind the notice to the final payload too.
function Sync-NetworkNotices([string]$Stage, [string]$Arch, [switch]$AfterSigning) {
    if (!(Test-NetworkPayload $Arch)) { return }
    foreach ($name in 'rltsnet.dll', 'libzt-shared.dll') {
        $path = Join-Path $Stage $name
        $digest = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        $record = [IO.File]::ReadAllText("$path.notices.txt")
        $lines = $record -split "`n", 2
        if ($lines.Count -ne 2 -or $lines[1] -notmatch '(?m)^--- ' -or
            $lines[0].TrimEnd() -cnotmatch ('^' + [regex]::Escape($name) + ' SHA256 [a-f0-9]{64}$')) {
            throw "Invalid network notice for $name"
        }
        if ($lines[0].TrimEnd() -ceq "$name SHA256 $digest") { continue }
        if (!$AfterSigning) { throw "Network digest mismatch for $name" }
        [IO.File]::WriteAllText("$path.notices.txt", "$name SHA256 $digest`nUnsigned $record")
    }
}

function Get-ReleaseBinaries([ValidateSet('x86_64', 'arm64')][string]$Arch) {
    'nightjar.exe', 'assistant/rubylight-mcp.exe', 'SDL3.dll', 'avcodec-63.dll', 'avutil-61.dll', 'libdav1d-7.dll',
    'libiconv-2.dll', 'libopus-0.dll', 'libpyrowave-shared-1.dll'
    if (Test-NetworkPayload $Arch) { 'rltsnet.dll', 'libzt-shared.dll' }
    if ($Arch -eq 'arm64') { 'libc++.dll', 'assistant/libunwind.dll' }
    else { 'libgcc_s_seh-1.dll', 'libstdc++-6.dll', 'libwinpthread-1.dll' }
}

function Get-ReleaseEntries([string]$Arch) {
    @(
        Get-ReleaseBinaries $Arch
        if (Test-NetworkPayload $Arch) { 'rltsnet.dll.notices.txt', 'libzt-shared.dll.notices.txt' }
        'README.md', 'pyrowave-sdk-build-info.txt', 'licenses-dav1d/COPYING',
        'licenses-ffmpeg/0001-dxva-hevc-rext.patch', 'licenses-ffmpeg/COPYING.LGPLv2.1',
        'licenses-ffmpeg/LICENSE.md', 'licenses-ffmpeg/SOURCE.txt',
        'licenses-libde265/COPYING', 'licenses-libde265/SOURCE.txt',
        'licenses-nightjar/CONTRIBUTORS.md', 'licenses-nightjar/Figtree-OFL.txt',
        'licenses-nightjar/EguiFonts-LICENSES.txt', 'licenses-nightjar/PluginFonts-OFL.txt',
        'licenses-nightjar/Nightjar-GPL-3.0.txt', 'licenses-nightjar/NOTICE-DECODERS.txt',
        'licenses-nightjar/NOTICE-FSR1.txt', 'licenses-nightjar/NOTICE-SGSR1.txt',
        'licenses-nightjar/NOTICE-SOUNDS.txt',
        'licenses-nightjar/pyrowave_notices.txt', 'licenses-sonora/NOTICE-SONORA.txt',
        'licenses-pyrowave/LICENSE', 'licenses-pyrowave/LICENSE.Granite',
        'licenses-pyrowave/LICENSE.volk.md', 'licenses-pyrowave/LICENSE.winpthreads'
        if ($Arch -eq 'arm64') { 'licenses-llvm/LICENSE.libc++', 'licenses-llvm/LICENSE.libunwind', 'licenses-pyrowave/LICENSE.llvm-runtime' }
        else { 'licenses-pyrowave/LICENSE.gcc-runtime-exception' }
    )
}

function Expand-ReleasePayload([string]$Zip, [string]$Stage, [string]$Arch) {
    $expected = Get-ReleaseEntries $Arch
    # Check before extraction, including duplicate names and Windows path aliases.
    $remaining = [Collections.Generic.HashSet[string]]::new([string[]]$expected, [StringComparer]::Ordinal)
    $archive = [IO.Compression.ZipFile]::OpenRead($Zip)
    try {
        foreach ($entry in $archive.Entries) {
            if (!$remaining.Remove($entry.FullName.Replace('\', '/'))) {
                throw "Unexpected or duplicate entry in $Zip - $($entry.FullName)"
            }
        }
        if ($remaining.Count) { throw "Missing from $Zip - $($remaining -join ', ')" }
    } finally { $archive.Dispose() }
    Expand-Archive -LiteralPath $Zip -DestinationPath $Stage
    $machine = if ($Arch -eq 'arm64') { 0xAA64 } else { 0x8664 }
    foreach ($name in Get-ReleaseBinaries $Arch) {
        $path = Join-Path $Stage $name
        $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($path))
        try {
            if ($reader.ReadUInt16() -ne 0x5A4D) { throw "Missing MZ header in $path" }
            $reader.BaseStream.Position = 0x3C
            $reader.BaseStream.Position = $reader.ReadUInt32()
            if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $machine) {
                throw "Expected a $Arch PE file at $path"
            }
            $reader.BaseStream.Position += 16
            if ([bool]($reader.ReadUInt16() -band 0x2000) -ne ($name -like '*.dll')) {
                throw "Wrong PE file type at $path"
            }
        } finally { $reader.Dispose() }
    }
    Sync-NetworkNotices $Stage $Arch
}

function Get-UnsignedBinaries([string]$Stage, [string]$Arch) {
    foreach ($name in Get-ReleaseBinaries $Arch) {
        $signature = Get-AuthenticodeSignature -LiteralPath (Join-Path $Stage $name)
        if ($signature.Status -eq 'NotSigned') { $name }
        elseif ($name -like '*.exe' -or $signature.Status -ne 'Valid' -or $signature.SignatureType -ne 'Authenticode') {
            throw "Unexpected signature on $name in $Stage ($($signature.Status))"
        }
    }
}

function Assert-Signed([string]$Path, [string]$Thumbprint) {
    $signature = Get-AuthenticodeSignature -LiteralPath $Path
    if ($signature.SignatureType -ne 'Authenticode' -or $signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $Thumbprint -or !$signature.TimeStamperCertificate) {
        throw "$Path lacks a valid timestamped signature by $Thumbprint ($($signature.Status))"
    }
}
