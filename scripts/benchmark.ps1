# Run manually in a disposable, single-monitor Windows 11 session.
[CmdletBinding(DefaultParameterSetName='Measure')]
param(
    [Parameter(ParameterSetName='Measure')][switch]$DisposableVm,
    [Parameter(ParameterSetName='Measure')][string]$Exe = "$PSScriptRoot/../target/release/smoothdeck.exe",
    [Parameter(ParameterSetName='Measure')][ValidateRange(1, 50)][int]$Rounds = 5,
    [Parameter(ParameterSetName='Measure')][ValidateRange(1, 600)][int]$IdleSeconds = 60,
    [Parameter(ParameterSetName='Measure')][ValidateRange(10, 100)][int]$Pairs = 20,
    [Parameter(ParameterSetName='Measure')][string]$OutputDirectory,
    [Parameter(ParameterSetName='Summarize', Mandatory)][string]$Summarize
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Get-Percentile([double[]]$Samples, [double]$Fraction) {
    if (!$Samples.Count) { throw 'No samples' }
    $ordered = @($Samples | Sort-Object)
    return $ordered[[Math]::Ceiling($ordered.Count * $Fraction) - 1]
}

function Get-Summary($Report) {
    if ($Report.schema -ne 1 -or !$Report.runs.Count -or $Report.runs.Count -ne $Report.rounds) {
        throw 'Incomplete measurement'
    }
    $times = foreach ($run in $Report.runs) {
        if ($run.toggleMs.Count -ne 2 * $Report.pairs) { throw 'Incomplete toggle sample' }
        $run.toggleMs
    }
    [pscustomobject]@{
        rounds = $Report.runs.Count
        coldProfileMedianMs = Get-Percentile $Report.runs.coldProfileMs 0.5
        idleCpuMedianPct = Get-Percentile $Report.runs.idleCpuPct 0.5
        workingSetMaxMiB = ($Report.runs.workingSetMaxMiB | Measure-Object -Maximum).Maximum
        handlesMax = ($Report.runs.handlesMax | Measure-Object -Maximum).Maximum
        toggleSamples = $times.Count
        toggleP95Ms = Get-Percentile $times 0.95
    }
}

if ($PSCmdlet.ParameterSetName -eq 'Summarize') {
    Get-Summary (Get-Content -LiteralPath $Summarize -Raw -Encoding UTF8 | ConvertFrom-Json)
    return
}
if (!$DisposableVm -or $env:OS -ne 'Windows_NT' -or ![Environment]::UserInteractive -or
    [Environment]::OSVersion.Version.Build -lt 22000) {
    throw 'NOT RUN: use -DisposableVm only on an isolated interactive Windows 11 VM.'
}

if (-not [Environment]::Is64BitProcess -or (Get-CimInstance Win32_OperatingSystem).ProductType -ne 1) {
    throw 'NOT RUN: requires 64-bit PowerShell on a Windows client.'
}
if ($env:SMOOTHDECK_REVIEW_ID -and $env:SMOOTHDECK_REVIEW_ID -cnotmatch '^[0-9a-f]{32}\z') {
    throw 'Invalid SMOOTHDECK_REVIEW_ID.'
}

Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;

public static class SmoothDeckProbe {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    public static extern IntPtr FindWindow(string cls, string title);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetDpiForSystem();
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    static extern uint RegisterWindowMessage(string name);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint msg, IntPtr param, IntPtr data);
    [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr h, int index);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(
        IntPtr h, uint msg, IntPtr w, IntPtr l, uint flags, uint timeout, out UIntPtr result);

    static readonly uint ipc = RegisterWindowMessage("SmoothDeckToggleInstance");
    static bool Owns(IntPtr h, int pid) {
        uint owner;
        return h != IntPtr.Zero && GetWindowThreadProcessId(h, out owner) != 0 && owner == pid;
    }
    public static bool Ready(int pid) {
        var desktop = FindWindow("SmoothDeckDesktop", null);
        var host = FindWindow("SmoothDeckHost", null);
        UIntPtr result;
        return Owns(desktop, pid) && Owns(host, pid) && IsWindowVisible(desktop)
            && SendMessageTimeout(host, 0, IntPtr.Zero, IntPtr.Zero, 2, 500, out result) != IntPtr.Zero;
    }
    public static void Send(int pid, int command) {
        var host = FindWindow("SmoothDeckHost", null);
        if (!Owns(host, pid) || ipc == 0 || !PostMessage(host, ipc, new IntPtr(command), IntPtr.Zero))
            throw new InvalidOperationException("No responsive SmoothDeck host owned by trial");
    }
    public static double Toggle(int pid, bool toOverlay) {
        var desktop = FindWindow("SmoothDeckDesktop", null);
        if (!Owns(desktop, pid) || ((GetWindowLong(desktop, -20) & 8) != 0) == toOverlay)
            throw new InvalidOperationException("Unexpected starting overlay state");
        var elapsed = Stopwatch.StartNew();
        Send(pid, 1);
        while (elapsed.ElapsedMilliseconds < 3000) {
            if (!Owns(desktop, pid)) throw new InvalidOperationException("Lost trial window");
            if (((GetWindowLong(desktop, -20) & 8) != 0) == toOverlay)
                return elapsed.Elapsed.TotalMilliseconds;
            Thread.Sleep(1);
        }
        throw new TimeoutException("Overlay toggle timed out");
    }
}
'@

if ([SmoothDeckProbe]::FindWindow('SmoothDeckHost', $null) -ne [IntPtr]::Zero -or
    [SmoothDeckProbe]::FindWindow('Shell_TrayWnd', $null) -eq [IntPtr]::Zero -or
    [SmoothDeckProbe]::GetSystemMetrics(80) -ne 1) {
    throw 'NOT RUN: close SmoothDeck first and use single-monitor Explorer.'
}
$binary = (Get-Item -LiteralPath $Exe).FullName
if (!$OutputDirectory) {
    $OutputDirectory = Join-Path ([IO.Path]::GetTempPath()) ("deck-bench-" + [guid]::NewGuid())
}
$root = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
Write-Host "Evidence directory: $root"
$report = [ordered]@{
    schema = 1
    capturedUtc = [DateTime]::UtcNow.ToString('o')
    finishedUtc = $null
    runtime = 'windows11'
    reviewId = $env:SMOOTHDECK_REVIEW_ID
    binarySha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $binary).Hash
    windowsBuild = [Environment]::OSVersion.Version.ToString()
    cpu = @(Get-CimInstance Win32_Processor | Select-Object -ExpandProperty Name)
    logicalProcessors = [Environment]::ProcessorCount
    graphics = @(Get-CimInstance Win32_VideoController | Select-Object Name, DriverVersion,
        CurrentHorizontalResolution, CurrentVerticalResolution, CurrentRefreshRate)
    dpi = [SmoothDeckProbe]::GetDpiForSystem()
    rounds = $Rounds
    idleSeconds = $IdleSeconds
    pairs = $Pairs
    runs = @()
}
foreach ($round in 1..$Rounds) {
    $profileDir = (New-Item -ItemType Directory -Path (Join-Path $root "trial-$round")).FullName
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.UseShellExecute = $false
    $info.FileName = $binary
    $info.Arguments = '--try'
    $info.EnvironmentVariables['SMOOTHDECK_HOME'] = $profileDir
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $app = [Diagnostics.Process]::Start($info)
    try {
        while (![SmoothDeckProbe]::Ready($app.Id)) {
            if ($app.HasExited -or $timer.Elapsed.TotalSeconds -gt 30) { throw 'Trial startup failed' }
            Start-Sleep -Milliseconds 10
        }
        $cold = $timer.Elapsed.TotalMilliseconds
        Start-Sleep -Seconds 5
        $app.Refresh()
        $cpuStart = $app.TotalProcessorTime
        $handleStart = $app.HandleCount
        $handleMax = $handleStart
        $workingMax = $app.WorkingSet64
        $timer.Restart()
        foreach ($sample in 1..$IdleSeconds) {
            Start-Sleep -Seconds 1
            $app.Refresh()
            if ($app.HasExited) { throw 'Trial exited during idle sampling' }
            $handleMax = [Math]::Max($handleMax, $app.HandleCount)
            $workingMax = [Math]::Max($workingMax, $app.WorkingSet64)
        }
        $cpuUsed = ($app.TotalProcessorTime - $cpuStart).TotalSeconds
        $cpuPct = 100 * $cpuUsed / $timer.Elapsed.TotalSeconds / $report.logicalProcessors
        $handleDelta = $app.HandleCount - $handleStart
        $times = foreach ($pair in 1..$Pairs) {
            foreach ($toOverlay in @($true, $false)) {
                [SmoothDeckProbe]::Toggle($app.Id, $toOverlay)
                Start-Sleep -Milliseconds 350
            }
        }
        [SmoothDeckProbe]::Send($app.Id, 2)
        if (!$app.WaitForExit(10000) -or $app.ExitCode -ne 0) { throw 'Trial did not exit cleanly' }
        if (Test-Path -LiteralPath (Join-Path $profileDir 'native_shell_state.json')) {
            throw 'Unexpected shell journal in trial profile'
        }
        $report.runs += [ordered]@{
            round = $round
            coldProfileMs = $cold
            idleCpuPct = $cpuPct
            workingSetMaxMiB = $workingMax / 1MB
            handlesMax = $handleMax
            idleHandleDelta = $handleDelta
            toggleMs = @($times)
            toggleP95Ms = Get-Percentile $times 0.95
        }
        $report.finishedUtc = [DateTime]::UtcNow.ToString('o')
        $report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $root 'samples.json') -Encoding utf8
    } finally {
        if (!$app.HasExited) { $app.Kill(); $app.WaitForExit(5000) | Out-Null }
        $app.Dispose()
    }
}
Get-Summary $report
