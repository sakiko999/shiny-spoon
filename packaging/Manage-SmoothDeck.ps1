#Requires -Version 7.2
<#
.SYNOPSIS
  Check a signed SmoothDeck binary or manage a current-user installation.
.DESCRIPTION
  Obtain the expected binary SHA-256 and the signer's certificate SHA-256
  independently. Run as the normal user. No downloads, elevation, forced
  termination or change to the desktop. See docs/INSTALLATION.md.
#>
[CmdletBinding()]
param(
    [ValidateSet('Check','Status','Install','Upgrade','Backup','Rollback','Uninstall')]
    [string]$Action = 'Status',
    [string]$Source,
    [string]$ExpectedSha256,
    [string]$PublisherSha256,
    [switch]$RestoreProfile
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Get-DeckPaths([string]$Base) {
    $programs = Join-Path $Base 'Programs'
    return @{
        App = Join-Path $programs 'SmoothDeck'
        Stage = Join-Path $programs 'SmoothDeck.staged'
        Retired = Join-Path $programs 'SmoothDeck.retired'
        Data = Join-Path $Base 'SmoothDeck'
        Backups = Join-Path $Base 'SmoothDeck.backups'
        Notices = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../docs/licenses'))
    }
}

function Test-DeckEntry([string]$Path) {
    try { $attributes = [IO.File]::GetAttributes($Path) }
    catch [IO.FileNotFoundException] { return $false }
    catch [IO.DirectoryNotFoundException] { return $false }
    if ($attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
        throw 'A reparse point or symbolic link is not a managed path.'
    }
    return $true
}

function Assert-DeckLocal([string]$Path) {
    if (-not [IO.Path]::IsPathFullyQualified($Path) -or
        ($IsWindows -and ($Path -notmatch '^[a-z]:\\' -or $Path.Substring(2).Contains(':')))) {
        throw 'Expected a local absolute path.'
    }
    if ($IsWindows -and [IO.DriveInfo]::new([IO.Path]::GetPathRoot($Path)).DriveType -ne 'Fixed') {
        throw 'Use a local fixed drive.'
    }
    $parent = $Path
    while ($parent) {
        $null = Test-DeckEntry $parent
        $parent = [IO.Path]::GetDirectoryName($parent)
    }
}

function Get-DeckVersion([string]$Value) {
    # The fourth component orders prereleases below the corresponding stable release.
    if ($Value -cnotmatch '^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})(?:-rc\.([1-9][0-9]{0,4}))?\z') {
        throw 'Unsupported product version.'
    }
    $revision = if ($Matches.ContainsKey(4)) { [int]$Matches[4] } else { 65536 }
    $major = [int]$Matches[1]
    $minor = [int]$Matches[2]
    $patch = [int]$Matches[3]
    if ($major -gt 65535 -or $minor -gt 65535 -or $patch -gt 65535 -or
        ($Matches.ContainsKey(4) -and $revision -gt 65535)) {
        throw 'Unsupported product version.'
    }
    return [version]::new($major,$minor,$patch,$revision)
}

function Assert-DeckHash([string]$Value) {
    if ($Value -notmatch '^[a-f0-9]{64}\z') { throw 'Expected a SHA-256 digest in hexadecimal.' }
}

function Get-DeckSignedVersion([string]$Path, [string]$Publisher) {
    if (-not $IsWindows) { throw 'Windows Authenticode is required.' }
    try { $signature = Microsoft.PowerShell.Security\Get-AuthenticodeSignature -LiteralPath $Path }
    catch { throw "Could not verify the Windows Authenticode signature." }
    if ($signature.Status -ne 'Valid' -or $signature.SignatureType -ne 'Authenticode' -or
        $null -eq $signature.SignerCertificate -or $null -eq $signature.TimeStamperCertificate) {
        throw 'A valid, embedded and timestamped Authenticode signature is required.'
    }
    $fingerprint = $signature.SignerCertificate.GetCertHashString([Security.Cryptography.HashAlgorithmName]::SHA256)
    if ($fingerprint -ne $Publisher) { throw 'Unexpected publisher certificate.' }
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    if ($info.ProductName -cne 'SmoothDeck' -or $info.OriginalFilename -cne 'smoothdeck.exe' -or
        $info.FileVersion -cne $info.ProductVersion -or
        $info.IsPreRelease -ne $info.ProductVersion.Contains('-rc.')) {
        throw 'Unexpected Windows product name or version.'
    }
    return $info.ProductVersion
}

function Get-DeckBinary([string]$Path, [string]$Digest, [string]$Publisher) {
    Assert-DeckHash $Digest
    Assert-DeckHash $Publisher
    Assert-DeckLocal $Path
    if (-not [IO.File]::Exists($Path) -or [IO.Path]::GetExtension($Path) -ne '.exe') {
        throw 'Expected a local executable file.'
    }
    # Hold a read-only sharing lease through Authenticode and the hash check.
    $stream = [IO.File]::Open($Path, 'Open', 'Read', 'Read')
    try {
        $actual = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $Digest) { throw 'Executable SHA-256 mismatch.' }
        $version = Get-DeckSignedVersion $Path $Publisher
        $null = Get-DeckVersion $version
        return @{sha256=$actual; version=$version; publisher=$Publisher.ToLowerInvariant()}
    } finally { $stream.Dispose() }
}

function Get-DeckTree([string]$Root, [string]$CopyTo) {
    # Hash file names, directory entries, lengths and contents in ordinal order.
    # Enumerate the tree itself, never file paths from an untrusted receipt.
    Assert-DeckLocal $Root
    if (-not [IO.Directory]::Exists($Root)) { throw 'Missing directory.' }
    if ($CopyTo) {
        Assert-DeckLocal $CopyTo
        if (Test-DeckEntry $CopyTo) { throw 'Snapshot destination already exists.' }
        $null = [IO.Directory]::CreateDirectory($CopyTo)
    }
    $pending = [Collections.Generic.Stack[string]]::new()
    $pending.Push($Root)
    $hasher = [Security.Cryptography.IncrementalHash]::CreateHash([Security.Cryptography.HashAlgorithmName]::SHA256)
    $count = 0
    $bytes = [long]0
    try {
        while ($pending.Count) {
            $directory = $pending.Pop()
            $children = [IO.Directory]::GetFileSystemEntries($directory)
            [Array]::Sort($children, [StringComparer]::Ordinal)
            foreach ($entry in $children) {
                if (-not (Test-DeckEntry $entry)) { throw 'Entry changed during backup.' }
                if (++$count -gt 100000) { throw 'Profile has more than 100000 entries. Back up manually.' }
                $rel = [IO.Path]::GetRelativePath($Root, $entry)
                $name = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($rel))
                if ($CopyTo) { $target = [IO.Path]::Combine($CopyTo,$rel) }
                if ([IO.Directory]::Exists($entry)) {
                    $pending.Push($entry)
                    $record = "D $name"
                    if ($CopyTo) { $null = [IO.Directory]::CreateDirectory($target) }
                } else {
                    $stream = [IO.File]::Open($entry,'Open','Read','Read')
                    try {
                        $bytes += $stream.Length
                        $hash = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash
                        $record = "F $name $($stream.Length) $hash"
                        if ($CopyTo) {
                            $stream.Position = 0
                            $output = [IO.File]::Open($target,'CreateNew','Write','None')
                            try { $stream.CopyTo($output); $output.Flush($true) }
                            finally { $output.Dispose() }
                        }
                    } finally { $stream.Dispose() }
                }
                $hasher.AppendData([Text.Encoding]::ASCII.GetBytes($record + [char]10))
            }
        }
        return @{entries=$count; bytes=$bytes; sha256=[Convert]::ToHexString($hasher.GetHashAndReset()).ToLowerInvariant()}
    } finally { $hasher.Dispose() }
}

function Write-DeckJson([string]$Path, $Value) {
    $data = [Text.Encoding]::UTF8.GetBytes((ConvertTo-Json -InputObject $Value -Depth 8 -Compress))
    $handle = [IO.File]::Open($Path, 'CreateNew', 'Write', 'None')
    try { $handle.Write($data); $handle.Flush($true) }
    finally { $handle.Dispose() }
}

function Assert-NoPendingRecovery([string]$Directory) {
    foreach ($name in 'native_shell_state.json','workspace-state.json') {
        if (Test-DeckEntry (Join-Path $Directory $name)) {
            throw "Resolve pending $name with the original program before changing this installation."
        }
    }
}

function Copy-DeckTree([string]$From,[string]$To) {
    $before = Get-DeckTree $From $To
    $after = Get-DeckTree $To
    if ($before.sha256 -ne $after.sha256 -or $before.sha256 -ne (Get-DeckTree $From).sha256) {
        throw 'Snapshot changed during copy. Kept both directories.'
    }
    return $before
}

function New-DeckSnapshot($Paths) {
    Assert-NoPendingRecovery $Paths.Data
    $id = [guid]::NewGuid().ToString('N')
    $place = Join-Path $Paths.Backups $id
    Assert-DeckLocal $place
    if (Test-DeckEntry $place) { throw 'Existing backup.' }
    $null = [IO.Directory]::CreateDirectory($place)
    $snapshot = @{id=$id; present=(Test-DeckEntry $Paths.Data)}
    if ($snapshot.present) {
        $snapshot += (Copy-DeckTree $Paths.Data (Join-Path $place 'data'))
    }
    Write-DeckJson (Join-Path $place 'snapshot.json') $snapshot
    return $snapshot
}

function Assert-DeckNotices([string]$Directory) {
    Assert-DeckLocal $Directory
    $files = [IO.Directory]::GetFileSystemEntries($Directory)
    if ($files.Length -ne 4) { throw 'Unexpected license directory contents.' }
    foreach ($file in $files) {
        if (-not (Test-DeckEntry $file) -or -not [IO.File]::Exists($file) -or
            [IO.Path]::GetFileName($file) -cnotmatch '^(Apache-2\.0|Dependencies|SmoothDeck-MIT|Rust-[0-9]+\.[0-9]+\.[0-9]+)\.txt\z') {
            throw 'Unexpected license file.'
        }
    }
    foreach ($name in 'Apache-2.0.txt','Dependencies.txt','SmoothDeck-MIT.txt') {
        if (-not [IO.File]::Exists((Join-Path $Directory $name))) { throw 'Missing license file.' }
    }
}

function Read-DeckInstall([string]$Root,[string]$Publisher,[switch]$Previous) {
    Assert-DeckLocal $Root
    $receipt = Join-Path $Root 'receipt.json'
    if (-not (Test-DeckEntry $receipt) -or -not [IO.File]::Exists($receipt) -or
        [IO.FileInfo]::new($receipt).Length -gt 8192) {
        throw 'Missing or invalid installation receipt.'
    }
    $record = ConvertFrom-Json -AsHashtable -InputObject ([IO.File]::ReadAllText($receipt))
    if ($record.format -ne 1 -or $record.product -cne 'SmoothDeck' -or $record.current.publisher -ne $Publisher) {
        throw 'Unknown installation or publisher.'
    }
    $names = @('receipt.json','smoothdeck.exe','licenses')
    if ($null -ne $record.restore) {
        if ($Previous -or $record.restore.id -isnot [string] -or $record.restore.id -cnotmatch '^[0-9a-f]{32}\z' -or $record.restore.present -isnot [bool]) {
            throw 'Unexpected previous installation reference.'
        }
        if ($record.restore.present) { Assert-DeckHash $record.restore.sha256 }
        $names += 'previous'
    }
    foreach ($path in [IO.Directory]::GetFileSystemEntries($Root)) {
        if (-not (Test-DeckEntry $path) -or $names -cnotcontains [IO.Path]::GetFileName($path)) {
            throw 'Unexpected installation content. Preserving the entire directory.'
        }
    }
    $file = Join-Path $Root 'smoothdeck.exe'
    $binary = Get-DeckBinary $file $record.current.sha256 $Publisher
    if ($record.current.version -cne $binary.version) { throw 'Unexpected installed version.' }
    $licenses = Join-Path $Root 'licenses'
    Assert-DeckNotices $licenses
    if ((Get-DeckTree $licenses).sha256 -ne $record.notices) { throw 'License digest mismatch.' }
    $prior = $null
    if ($null -ne $record.restore) {
        $prior = Read-DeckInstall (Join-Path $Root 'previous') $Publisher -Previous
        if ((Get-DeckVersion $prior.current.version) -ge (Get-DeckVersion $binary.version)) {
            throw 'Unexpected previous version.'
        }
        if ($prior.current.sha256 -ne $record.previousSha256) { throw 'Previous executable SHA-256 mismatch.' }
    }
    return @{current=$binary; notices=$record.notices; previous=$prior; restore=$record.restore}
}

function New-DeckInstall([string]$Root,[string]$File,$Binary,[string]$Notices,$Old,$Backup) {
    if (Test-DeckEntry $Root) { throw 'Installation staging folder already exists.' }
    Assert-DeckNotices $Notices
    $null = [IO.Directory]::CreateDirectory($Root)
    [IO.File]::Copy($File,(Join-Path $Root 'smoothdeck.exe'),$false)
    $noticeTree = Copy-DeckTree $Notices (Join-Path $Root 'licenses')
    $receipt = @{format=1; product='SmoothDeck'; current=$Binary; notices=$noticeTree.sha256; restore=$null}
    if ($Old) {
        $receipt.restore = $Backup
        $receipt.previousSha256 = $Old.current.sha256
    }
    Write-DeckJson (Join-Path $Root 'receipt.json') $receipt
}

function Copy-DeckInstall([string]$From,[string]$To,$Existing) {
    New-DeckInstall $To (Join-Path $From 'smoothdeck.exe') $Existing.current (Join-Path $From 'licenses') $null $null
    $copy = Read-DeckInstall $To $Existing.current.publisher -Previous
    if ($copy.notices -ne $Existing.notices) { throw 'Previous installation changed during copy.' }
}

function Remove-DeckInstall([string]$Root, [string]$Publisher) {
    # Validate once more and remove only enumerated product files. No recursive
    # deletion of the app directory, the user profile or a user-provided path.
    $record = Read-DeckInstall $Root $Publisher
    if ($record.previous) { Remove-DeckInstall (Join-Path $Root 'previous') $Publisher }
    $licenses = Join-Path $Root 'licenses'
    Assert-DeckNotices $licenses
    foreach ($file in [IO.Directory]::GetFiles($licenses)) { [IO.File]::Delete($file) }
    [IO.Directory]::Delete($licenses)
    [IO.File]::Delete((Join-Path $Root 'smoothdeck.exe'))
    [IO.File]::Delete((Join-Path $Root 'receipt.json'))
    [IO.Directory]::Delete($Root)
}

function Get-DeckStartupMatches([string]$Exe, [string]$Value) {
    return [string]::Equals($Value,('"' + $Exe + '"'),[StringComparison]::OrdinalIgnoreCase)
}

function Remove-DeckStartup([string]$Exe) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Run',$true)
    if ($null -eq $key) { return }
    try {
        $value = $key.GetValue('SmoothDeck',$null,[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($value -is [string] -and (Get-DeckStartupMatches $Exe $value)) { $key.DeleteValue('SmoothDeck',$false) }
    } finally { $key.Dispose() }
}

function Move-DeckFolder([string]$From,[string]$To) {
    [IO.Directory]::Move($From,$To)
}

function Invoke-DeckChange($Paths, [string]$Mode, [string]$Package, [string]$Digest, [string]$Publisher, [switch]$RestoreProfile) {
    Assert-DeckHash $Publisher
    if ($Mode -notin 'Install','Upgrade','Rollback','Uninstall','Status','Backup') { throw 'Unknown action.' }
    if ($RestoreProfile -and $Mode -ne 'Rollback') { throw 'Profile restore requires Rollback.' }
    foreach ($folder in $Paths.App,$Paths.Stage,$Paths.Retired,$Paths.Data,$Paths.Backups) {
        Assert-DeckLocal $folder
    }
    if ((Test-DeckEntry $Paths.Stage) -or (Test-DeckEntry $Paths.Retired)) {
        throw 'Interrupted change. Preserve the staged and retired directories for manual recovery.'
    }
    $old = $null
    $binary = $null
    if ($Mode -in 'Install','Upgrade') {
        $binary = Get-DeckBinary $Package $Digest $Publisher
        Assert-DeckNotices $Paths.Notices
    }
    if (Test-DeckEntry $Paths.App) {
        if ($Mode -eq 'Install') { throw 'Installation directory already exists. Use Upgrade for a managed copy.' }
        $old = Read-DeckInstall $Paths.App $Publisher
    } elseif ($Mode -notin 'Install','Status') { throw 'SmoothDeck is not installed.' }

    $result = @{schema=1; action=$Mode; current=$null; backup=$null; profileRestored=$false; previous=$null}
    if ($Mode -eq 'Status') {
        if ($old) {
            $result.current = $old.current
            if ($old.previous) { $result.previous = $old.previous.current }
        }
        return $result
    }
    if ($Mode -eq 'Upgrade' -and (Get-DeckVersion $binary.version) -le (Get-DeckVersion $old.current.version)) {
        throw 'Upgrade requires a newer version.'
    }
    if ($Mode -eq 'Rollback' -and -not $old.previous) { throw 'No previous installation.' }

    $restoreFrom = $null
    if ($RestoreProfile -and $old.restore.present) {
        $restoreFrom = Join-Path $Paths.Backups "$($old.restore.id)/data"
        Assert-NoPendingRecovery $restoreFrom
        if ((Get-DeckTree $restoreFrom).sha256 -ne $old.restore.sha256) { throw 'Profile snapshot was changed.' }
    }
    $result.backup = New-DeckSnapshot $Paths
    if ($Mode -eq 'Backup') {
        $result.current = $old.current
        return $result
    }

    # Build and verify the replacement before moving either live directory.
    if ($Mode -in 'Install','Upgrade') {
        New-DeckInstall $Paths.Stage $Package $binary $Paths.Notices $old $result.backup
        if ($old) { Copy-DeckInstall $Paths.App (Join-Path $Paths.Stage 'previous') $old }
    } elseif ($Mode -eq 'Rollback') {
        Copy-DeckInstall (Join-Path $Paths.App 'previous') $Paths.Stage $old.previous
    }
    $stageVerified = $false
    $retired = $false
    $promoted = $false
    $profileHeld = $false
    $profileChanged = $false
    $backupRoot = Join-Path $Paths.Backups $result.backup.id
    $held = Join-Path $backupRoot 'original'
    $incoming = Join-Path $backupRoot 'incoming'
    try {
        if ($Mode -ne 'Uninstall') {
            $staged = Read-DeckInstall $Paths.Stage $Publisher
            $stageVerified = $true
            $result.current = $staged.current
            if ($staged.previous) { $result.previous = $staged.previous.current }
        }
        if ($restoreFrom) {
            $copy = Copy-DeckTree $restoreFrom $incoming
            if ($copy.sha256 -ne $old.restore.sha256) { throw 'Profile snapshot changed.' }
            Assert-NoPendingRecovery $incoming
        }
        Assert-NoPendingRecovery $Paths.Data
        if ($old) {
            $verified = Read-DeckInstall $Paths.App $Publisher
            if ($old.current.sha256 -ne $verified.current.sha256) { throw 'Installation changed.' }
            Move-DeckFolder $Paths.App $Paths.Retired
            $retired = $true
        }
        if ($RestoreProfile) {
            if ($result.backup.present) {
                if ((Get-DeckTree $Paths.Data).sha256 -ne $result.backup.sha256) { throw 'Profile changed after backup.' }
                Move-DeckFolder $Paths.Data $held
                $profileHeld = $true
            } elseif (Test-DeckEntry $Paths.Data) { throw 'Profile created after backup.' }
            if ($restoreFrom) {
                Move-DeckFolder $incoming $Paths.Data
                $profileChanged = $true
            }
            $result.profileRestored = $true
        }
        if ($Mode -ne 'Uninstall') {
            Move-DeckFolder $Paths.Stage $Paths.App
            $promoted = $true
            $verified = Read-DeckInstall $Paths.App $Publisher
            if ($verified.current.sha256 -ne $result.current.sha256) { throw 'Installed program changed.' }
        } else {
            Remove-DeckStartup (Join-Path $Paths.App 'smoothdeck.exe')
        }
    } catch {
        # Reverse in dependency order. An interrupted recovery keeps every
        # surviving directory and blocks subsequent changes.
        if ($promoted) { Move-DeckFolder $Paths.App $Paths.Stage }
        if ($profileChanged) { Move-DeckFolder $Paths.Data $incoming }
        if ($profileHeld) { Move-DeckFolder $held $Paths.Data }
        if ($retired) { Move-DeckFolder $Paths.Retired $Paths.App }
        if ($stageVerified) { Remove-DeckInstall $Paths.Stage $Publisher }
        throw
    }
    if ($retired) { Remove-DeckInstall $Paths.Retired $Publisher }
    return $result
}

function Invoke-DeckManagement {
    if (-not $IsWindows -or -not [Environment]::Is64BitProcess -or [Environment]::OSVersion.Version.Build -lt 22000) {
        throw 'Use 64-bit PowerShell 7.2+ on Windows 11.'
    }
    Assert-DeckHash $PublisherSha256
    if ($RestoreProfile -and $Action -ne 'Rollback') { throw 'Profile restore requires Rollback.' }
    if ($Action -in 'Check','Install','Upgrade') {
        Assert-DeckHash $ExpectedSha256
        if (-not $Source) { throw 'Specify -Source smoothdeck.exe.' }
        $file = Get-Item -LiteralPath $Source -Force
        if ($file -isnot [IO.FileInfo]) { throw 'Expected an executable file.' }
        $package = $file.FullName
    } else {
        if ($Source -or $ExpectedSha256) { throw 'Unexpected source or digest for this action.' }
        $package = ''
    }
    if ($Action -eq 'Check') {
        return @{schema=1; action='Check'; current=(Get-DeckBinary $package $ExpectedSha256 $PublisherSha256)}
    }
    $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run as the normal user without elevation.'
    }
    $base = [Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
    if (-not $base -or $base -ne $env:LOCALAPPDATA -or $env:SMOOTHDECK_HOME) {
        throw 'This installer manages only the default current-user profile. Clear profile overrides first.'
    }
    $paths = Get-DeckPaths $base
    $locks = [Collections.Generic.List[Threading.Mutex]]::new()
    try {
        foreach ($name in 'Local\SmoothDeckSetup','Local\SmoothDeckSingleInstance','Local\SmoothDeckNativeShell','Local\SmoothDeckWorkspaceMove') {
            $created = $false
            $guard = [Threading.Mutex]::new($false,$name,[ref]$created)
            $locks.Add($guard)
            if (-not $created) { throw 'Exit SmoothDeck and complete all recovery or installation work first.' }
        }
        if ([Diagnostics.Process]::GetProcessesByName('smoothdeck').Length) { throw 'Exit all SmoothDeck processes first.' }
        return Invoke-DeckChange $paths $Action $package $ExpectedSha256 $PublisherSha256 -RestoreProfile:$RestoreProfile
    } finally { foreach ($guard in $locks) { $guard.Dispose() } }
}

if ($MyInvocation.InvocationName -ne '.') {
    try { Invoke-DeckManagement | ConvertTo-Json -Depth 8 -Compress }
    catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }
}
