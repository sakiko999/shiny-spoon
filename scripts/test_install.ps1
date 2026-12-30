#Requires -Version 7.2
# Test only the file transaction on synthetic, private data. Never use a real
# Windows profile, production signature, installed application or registry.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot '../packaging/Manage-SmoothDeck.ps1')
function Assert-Value($Condition, [string]$Reason) {
    if (-not $Condition) { throw $Reason }
}
function Assert-Rejection([scriptblock]$Test, [string]$Pattern) {
    try { & $Test | Out-Null }
    catch {
        if ($_.Exception.Message -notmatch $Pattern) { throw }
        return
    }
    throw "Expected failure matching $Pattern"
}
$folder = [IO.Directory]::CreateDirectory((Join-Path ([IO.Path]::GetTempPath()) ('deck-setup-' + [guid]::NewGuid().ToString('N'))))
try {
    $base = $folder.FullName
    $paths = Get-DeckPaths $base
    $signer = 'ab' * 32
    $ownedExe = Join-Path $paths.App 'smoothdeck.exe'
    $startup = '"' + $ownedExe + '"'
    Assert-Value (Get-DeckStartupMatches $ownedExe $startup) 'owned startup entry'
    foreach ($mismatch in @('', $ownedExe, ($startup + ' --try'), ($startup + ' '), '"different.exe"')) {
        Assert-Value (-not (Get-DeckStartupMatches $ownedExe $mismatch)) 'unrelated startup entry'
    }
    $older = Join-Path $base 'older.exe'
    $newer = Join-Path $base 'newer.exe'
    [IO.File]::WriteAllText($older, '1.0.0-rc.1')
    [IO.File]::WriteAllText($newer, '1.0.0')
    $one = (Get-FileHash -LiteralPath $older).Hash
    $two = (Get-FileHash -LiteralPath $newer).Hash
    Assert-Rejection { Get-DeckBinary $older $one $signer } 'signature|Windows|Authenticode'
    Assert-Rejection { Get-DeckBinary $older $two $signer } 'SHA-256'
    foreach ($bad in @('1.0', '1.0.0-rc.0', '01.2.3', '1.0.0-foo', '1.0.0+7', '1.0.0-rc.01', '1.0.0 ')) {
        Assert-Rejection { Get-DeckVersion $bad } 'version'
    }
    Assert-Value ((Get-DeckVersion '1.0.0-rc.10') -gt (Get-DeckVersion '1.0.0-rc.9')) 'RC order'
    Assert-Value ((Get-DeckVersion '1.0.0') -gt (Get-DeckVersion '1.0.0-rc.100')) 'stable order'
    Assert-Value ((Get-DeckVersion '1.1.0-rc.1') -gt (Get-DeckVersion '1.0.99')) 'minor order'

    # Only these test-local functions stand in for Windows providers.
    function Get-DeckSignedVersion($Path, $Publisher) {
        if ($Publisher -ne $signer) { throw 'Wrong test publisher' }
        return [IO.File]::ReadAllText($Path)
    }
    $script:removed = 0
    function Remove-DeckStartup($Exe) { $script:removed += 1 }
    function Invoke-Fixture([string]$Mode, $Candidate=$newer, $Digest=$two, [switch]$Restore) {
        Invoke-DeckChange $paths $Mode $Candidate $Digest $signer -RestoreProfile:$Restore
    }
    function Assert-Version([string]$Version) {
        $report = Invoke-Fixture Status
        Assert-Value ($report.current.version -ceq $Version) "Expected $Version"
    }

    Assert-Rejection { Invoke-Fixture Install $older $two } 'SHA-256'
    Assert-Value (-not (Test-Path $paths.App)) 'wrong hash created an installation'
    [void][IO.Directory]::CreateDirectory($paths.App)
    [IO.File]::WriteAllText((Join-Path $paths.App 'unrelated.txt'), 'user data')
    Assert-Rejection { Invoke-Fixture Install } 'already|unknown'
    Assert-Rejection { Invoke-Fixture Uninstall } 'receipt|unexpected|unknown'
    [IO.Directory]::Move($paths.App, (Join-Path $base 'keep'))
    $first = Invoke-Fixture Install $older $one
    Assert-Version '1.0.0-rc.1'
    Assert-Rejection { Invoke-Fixture Upgrade $older $one } 'newer'
    Assert-Rejection { Invoke-Fixture Rollback } 'previous'
    [void][IO.Directory]::CreateDirectory((Join-Path $paths.Data 'icons/图标'))
    $layout = Join-Path $paths.Data 'board.json'
    $userFile = Join-Path $paths.Data 'icons/图标/tile [3].png'
    [IO.File]::WriteAllText($layout, 'old layout')
    [IO.File]::WriteAllText($userFile, 'old icon')
    foreach ($name in @('native_shell_state.json', 'workspace-state.json')) {
        $journal = Join-Path $paths.Data $name
        [IO.File]::WriteAllText($journal, 'pending')
        Assert-Rejection { Invoke-Fixture Upgrade } 'pending'
        Assert-Rejection { Invoke-Fixture Uninstall } 'pending'
        Assert-Version '1.0.0-rc.1'
        [IO.File]::Delete($journal)
    }
    if (-not $IsWindows) {
        $link = Join-Path $paths.Data 'unsafe'
        [void][IO.Directory]::CreateSymbolicLink($link, $base)
        Assert-Rejection { Invoke-Fixture Upgrade } 'link|reparse'
        [IO.Directory]::Delete($link)
    }
    $null = [IO.Directory]::CreateDirectory($paths.Retired)
    Assert-Rejection { Invoke-Fixture Upgrade } 'Interrupted'
    [IO.Directory]::Delete($paths.Retired)
    Assert-Rejection { Invoke-DeckChange $paths Status '' '' ('cd' * 32) } 'publisher'
    $backup = (Invoke-Fixture Backup).backup
    Assert-Value ($backup.present -and $backup.entries -eq 4) 'incomplete profile tree'
    $update = Invoke-Fixture Upgrade
    Assert-Version '1.0.0'
    Assert-Value ($update.backup.sha256 -eq $backup.sha256) 'upgrade snapshot mismatch'
    Assert-Rejection { Invoke-Fixture Upgrade $older $one } 'newer'
    $installRecord = Join-Path $paths.App 'receipt.json'
    $trusted = [IO.File]::ReadAllText($installRecord)
    $altered = $trusted.Replace($update.backup.id, '../../keep')
    [IO.File]::WriteAllText($installRecord, $altered)
    Assert-Rejection { Invoke-Fixture Rollback -Restore } 'previous'
    [IO.File]::WriteAllText($installRecord, $trusted)
    $previousExe = Join-Path $paths.App 'previous/smoothdeck.exe'
    [IO.File]::WriteAllText($previousExe, 'different contents')
    Assert-Rejection { Invoke-Fixture Rollback } 'SHA-256'
    [IO.File]::WriteAllText($previousExe, '1.0.0-rc.1')
    [IO.File]::WriteAllText($layout, 'new layout')
    $saved = Join-Path $paths.Backups "$($update.backup.id)/data/board.json"
    [IO.File]::WriteAllText($saved, 'edited')
    Assert-Rejection { Invoke-Fixture Rollback -Restore } 'snapshot'
    Assert-Version '1.0.0'
    Assert-Value ([IO.File]::ReadAllText($layout) -ceq 'new layout') 'bad snapshot changed user data'
    [IO.File]::WriteAllText($saved, 'old layout')
    $back = Invoke-Fixture Rollback -Restore
    Assert-Version '1.0.0-rc.1'
    Assert-Value ([IO.File]::ReadAllText($layout) -ceq 'old layout') 'layout rollback'
    Assert-Value ([IO.File]::ReadAllText($userFile) -ceq 'old icon') 'icon rollback'
    Assert-Value ([IO.File]::ReadAllText((Join-Path $paths.Backups "$($back.backup.id)/data/board.json")) -ceq 'new layout') 'pre-rollback backup'
    $null = Invoke-Fixture Upgrade
    [IO.File]::WriteAllText($layout, 'kept new profile')
    $null = Invoke-Fixture Rollback
    Assert-Version '1.0.0-rc.1'
    Assert-Value ([IO.File]::ReadAllText($layout) -ceq 'kept new profile') 'binary rollback touched profile'
    $installed = Join-Path $paths.App 'smoothdeck.exe'
    [IO.File]::WriteAllText($installed, 'tampering')
    Assert-Rejection { Invoke-Fixture Uninstall } 'SHA-256'
    [IO.File]::WriteAllText($installed, '1.0.0-rc.1')
    $other = Join-Path $paths.App 'not-ours'
    [IO.File]::WriteAllText($other, 'user')
    Assert-Rejection { Invoke-Fixture Uninstall } 'unexpected|unknown'
    Assert-Value ([IO.File]::ReadAllText($other) -ceq 'user') 'unrelated file was changed'
    [IO.File]::Delete($other)
    $script:failSwap = $true
    function Move-DeckFolder($From,$To) {
        if ($script:failSwap -and $To -eq $paths.App -and $From -eq $paths.Stage) {
            $script:failSwap = $false
            throw 'simulated move failure'
        }
        [IO.Directory]::Move($From,$To)
    }
    Assert-Rejection { Invoke-Fixture Upgrade } 'simulated'
    Assert-Version '1.0.0-rc.1'
    $null = Invoke-Fixture Upgrade
    $script:failSwap = $true
    [IO.File]::WriteAllText($layout, 'active layout')
    Assert-Rejection { Invoke-Fixture Rollback -Restore } 'simulated'
    Assert-Version '1.0.0'
    Assert-Value ([IO.File]::ReadAllText($layout) -ceq 'active layout') 'failed rollback changed user data'
    Assert-Value ($script:removed -eq 0) 'early startup cleanup'
    $null = Invoke-Fixture Uninstall
    Assert-Value ($script:removed -eq 1) 'missed startup cleanup'
    Assert-Value (-not (Test-Path $paths.App)) 'uninstall left app'
    Assert-Value ([IO.File]::ReadAllText($layout) -ceq 'active layout') 'uninstall removed user data'
    Assert-Value ([IO.File]::ReadAllText((Join-Path $base 'keep/unrelated.txt')) -ceq 'user data') 'unrelated data modified'
    Assert-Rejection { Invoke-Fixture Uninstall } 'installed'
    Write-Output 'Isolated installation transaction tests passed (synthetic binaries, no native acceptance).'
} finally {
    [IO.Directory]::Delete($folder.FullName, $true)
}
