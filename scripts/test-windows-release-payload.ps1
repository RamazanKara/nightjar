# Offline tests. Never load a packaged executable or use a signing key.
param([string]$From, [string]$Version)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'windows-release-payload.ps1')

function Assert-Rejected([scriptblock]$Action, [string]$Message) {
    try { $null = & $Action }
    catch {
        if ($_.Exception.Message -like $Message) { return }
        throw
    }
    throw "Expected rejection matching $Message"
}

function Get-AuthenticodeSignature([string]$LiteralPath) {
    if ((Split-Path $LiteralPath -Leaf) -eq $signedName) { return $signatureFixture }
    @{ Status = 'NotSigned' }
}

$root = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
New-Item -ItemType Directory $root | Out-Null
try {
    foreach ($arch in 'arm64', 'x86_64') {
        if ($From) {
            $zip = (Resolve-Path -LiteralPath (Join-Path $From "nightjar-desktop-$Version-windows-$arch.zip")).Path
            Expand-ReleasePayload $zip (Join-Path $root $arch) $arch
        }
        $signedName = 'SDL3.dll'
        $signatureFixture = @{
            Status = 'Valid'
            SignatureType = 'Authenticode'
            SignerCertificate = @{ Thumbprint = 'ours' }
            TimeStamperCertificate = 'timestamp'
        }
        $targets = @(Get-UnsignedBinaries $root $arch)
        $count = if ($arch -eq 'arm64') { 10 } else { 11 }
        $enabled = $env:RUBYLIGHT_NETWORK_SDKS -eq '1' -or ($arch -eq 'x86_64' -and $env:RUBYLIGHT_NETWORK_X64 -eq '1')
        if ($enabled) {
            foreach ($name in 'rltsnet.dll', 'libzt-shared.dll') {
                $dll = Join-Path $root $name
                [IO.File]::WriteAllText($dll, 'fixture')
                $hash = (Get-FileHash -LiteralPath $dll).Hash.ToLowerInvariant()
                [IO.File]::WriteAllText("$dll.notices.txt", "$name SHA256 $hash`r`n--- licenses`r`nfixture")
            }
            Sync-NetworkNotices $root $arch
            [IO.File]::AppendAllText($dll, 'simulated signature')
            Assert-Rejected { Sync-NetworkNotices $root $arch } '*digest mismatch*'
            Sync-NetworkNotices $root $arch -AfterSigning
            Sync-NetworkNotices $root $arch
            if (![IO.File]::ReadAllText("$dll.notices.txt").Contains("Unsigned $name SHA256 $hash")) {
                throw 'Missing original hash after signing'
            }
        }
        if ($enabled) { $count += 2 }
        foreach ($library in 'rltsnet.dll', 'libzt-shared.dll') {
            if (($library -in $targets) -ne $enabled -or
                ("$library.notices.txt" -in (Get-ReleaseEntries $arch)) -ne $enabled) {
                throw "Unexpected network SDK payload for $arch - $library"
            }
        }
        if ($targets.Count -ne $count -or $signedName -in $targets -or
            'nightjar.exe' -notin $targets -or 'assistant/rubylight-mcp.exe' -notin $targets -or 'avcodec-63.dll' -notin $targets -or 'avutil-61.dll' -notin $targets) {
            throw "Unexpected signing targets for $arch - $targets"
        }
        Assert-Signed $signedName 'ours'
        Assert-Rejected { Assert-Signed $signedName 'wrong' } '*lacks a valid*'
        $signatureFixture.TimeStamperCertificate = $null
        Assert-Rejected { Assert-Signed $signedName 'ours' } '*lacks a valid*'
        $signatureFixture.SignatureType = 'Catalog'
        Assert-Rejected { Get-UnsignedBinaries $root $arch } '*Unexpected signature*'
        $signatureFixture.SignatureType = 'Authenticode'
        $signatureFixture.Status = 'HashMismatch'
        Assert-Rejected { Get-UnsignedBinaries $root $arch } '*Unexpected signature*'
        $signatureFixture.Status = 'Valid'
        $signedName = 'nightjar.exe'
        Assert-Rejected { Get-UnsignedBinaries $root $arch } '*Unexpected signature*'

        $entries = Get-ReleaseEntries $arch
        $bad = Join-Path $root 'wrong-machine.zip'
        $archive = [IO.Compression.ZipFile]::Open($bad, 'Create')
        try {
            foreach ($entry in $entries) {
                $stream = $archive.CreateEntry($entry).Open()
                try {
                    # MZ and PE headers with the machine field left zero.
                    $header = [byte[]]::new(88)
                    $header[0], $header[1], $header[60], $header[64], $header[65] = 77, 90, 64, 80, 69
                    $stream.Write($header, 0, $header.Length)
                } finally { $stream.Dispose() }
            }
        } finally { $archive.Dispose() }
        Assert-Rejected { Expand-ReleasePayload $bad (Join-Path $root "bad-$arch") $arch } "Expected a $arch PE file*"
        Remove-Item -LiteralPath $bad

        foreach ($extra in 'other.dll', 'licenses-nightjar/extra.exe', 'SDL3.dll', '../SDL3.dll', '') {
            $zip = Join-Path $root 'fixture.zip'
            $archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
            try {
                foreach ($entry in $entries) {
                    if ($extra -or $entry -ne 'SDL3.dll') { $null = $archive.CreateEntry($entry) }
                }
                if ($extra) { $null = $archive.CreateEntry($extra) }
            } finally { $archive.Dispose() }
            $errorPattern = if ($extra) { 'Unexpected or duplicate*' } else { 'Missing from*' }
            Assert-Rejected { Expand-ReleasePayload $zip $root $arch } $errorPattern
            Remove-Item -LiteralPath $zip
        }
    }
} finally { Remove-Item -LiteralPath $root -Recurse -Force }
