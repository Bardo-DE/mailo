# Install mailo's MSI, start it, and uninstall it. As an administrator, on a Windows that is
# thrown away afterwards.
#
#   ./packaging/smoke/windows.ps1 -Msi <file> -Version <mailo version>
#
# What it proves: the MSI installs and uninstalls without an error, the program runs, and started
# with no account from the Start menu shortcut it opens a window, no console window with it, and
# is alive some seconds later; a `mailto:` link reaches it through the launcher. SmartScreen is
# not tried, and nothing reads what the window draws.
param(
    [Parameter(Mandatory)][string]$Msi,
    [Parameter(Mandatory)][string]$Version
)

$ErrorActionPreference = "Stop"
$Msi = (Resolve-Path $Msi).Path
$exe = Join-Path $env:ProgramFiles "mailo\mailo.exe"
$launcher = Join-Path $env:ProgramFiles "mailo\mailow.exe"
$shortcut = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\mailo.lnk"
$handler = "HKLM:\SOFTWARE\Classes\mailo.mailto\shell\open\command"
$work = New-Item -ItemType Directory -Path (Join-Path $env:TEMP "mailo-smoke-$PID")

function Fail($why) { throw "windows.ps1: $why" }

Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class Windows {
    delegate bool Each(IntPtr window, IntPtr unused);
    [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr unused);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int GetClassName(IntPtr window, StringBuilder name, int size);
    // The visible windows of a console host: the classic one's, and Windows Terminal's.
    public static IntPtr[] Consoles() {
        var found = new List<IntPtr>();
        EnumWindows((window, unused) => {
            var name = new StringBuilder(256);
            GetClassName(window, name, name.Capacity);
            var of = name.ToString();
            if (IsWindowVisible(window) && (of == "ConsoleWindowClass" || of == "CASCADIA_HOSTING_WINDOW_CLASS"))
                found.Add(window);
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
}
"@

# The console windows that are there now and were not in $before.
function New-Consoles($before) { @([Windows]::Consoles() | Where-Object { $before -notcontains $_ }) }

# The installed mailo.exe processes.
function Running { @(Get-Process mailo -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }) }

function Stop-Mailo {
    foreach ($process in Running) { $process.Kill(); $process.WaitForExit() }
}

# The one mailo.exe the launcher started, once it has a window. It has no console window, so a
# main window is mailo's own.
function Wait-Window {
    foreach ($second in 1..90) {
        Start-Sleep -Seconds 1
        $found = @(Running)
        if ($found.Count -gt 1) { Fail "$($found.Count) mailo.exe are running" }
        if ($found.Count -eq 1 -and $found[0].MainWindowHandle -ne [IntPtr]::Zero) { return $found[0] }
    }
    Fail "no window after 90 seconds (mailo.exe running: $(@(Running).Count))"
}

# msiexec returns at once unless it is waited for.
function Run-Msi([string]$verb) {
    $log = Join-Path $work "msiexec-$($verb.TrimStart('/')).log"
    $run = Start-Process msiexec.exe -Wait -PassThru `
        -ArgumentList $verb, "`"$Msi`"", "/qn", "/norestart", "/l*v", "`"$log`""
    if ($run.ExitCode -ne 0) {
        Get-Content $log -Tail 60
        Fail "msiexec $verb exited with $($run.ExitCode)"
    }
}

# What Apps and features lists as mailo.
function Installed {
    Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*" |
        Where-Object { $_.PSObject.Properties["DisplayName"] -and $_.DisplayName -eq "mailo" }
}

if (Test-Path $exe) { Fail "$exe is there before installing" }
Run-Msi "/i"
$licences = "LICENSE-MIT.txt", "LICENSE-APACHE.txt", "THIRD-PARTY-NOTICES.txt" |
    ForEach-Object { Join-Path $env:ProgramFiles "mailo\$_" }
foreach ($path in @($exe, $launcher, $shortcut, $handler) + $licences) {
    if (-not (Test-Path $path)) { Fail "$path is not there" }
}
$target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
if ($target -ne $launcher) { Fail "the Start menu runs $target, not $launcher" }
$command = (Get-ItemProperty $handler)."(default)"
if ($command -ne "`"$launcher`" `"%1`"") { Fail "mailto: runs $command" }
if (-not (Get-ItemProperty "HKLM:\SOFTWARE\RegisteredApplications").mailo) {
    Fail "mailo is not a registered application"
}
$installed = @(Installed)
if ($installed.Count -ne 1) { Fail "$($installed.Count) entries named mailo are installed" }
if ($installed[0].DisplayVersion -ne $Version) {
    Fail "installed version $($installed[0].DisplayVersion), not $Version"
}
$said = (& $exe --version) -join "`n"
if ($said.Trim() -ne "mailo $Version") { Fail "mailo --version says '$said', not 'mailo $Version'" }

# This machine has the Visual C++ runtime and a person's may not: the programs ask for none.
foreach ($program in $exe, $launcher) {
    $bytes = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($program))
    if ($bytes -match "(?i)VCRUNTIME140[_0-9]*\.dll") { Fail "$program needs $($Matches[0])" }
}

# Whether this session shows a console window at all: without that, seeing none proves nothing.
$before = [Windows]::Consoles()
$control = Start-Process cmd.exe -ArgumentList "/c", "ping -n 30 127.0.0.1 >nul" -PassThru
Start-Sleep -Seconds 3
$seen = @(New-Consoles $before).Count -gt 0
$control.Kill()
$control.WaitForExit()
if (-not $seen) { Write-Host "::warning::no console window is seen on this runner, so that mailo opens none is not checked" }

# From the Start menu shortcut, as the shell runs it.
$before = [Windows]::Consoles()
Start-Process $shortcut
try {
    $program = Wait-Window
    Start-Sleep -Seconds 10
    $program.Refresh()
    if ($program.HasExited) { Fail "it ended after showing its window" }
    if (@(New-Consoles $before).Count -ne 0) { Fail "a console window opened with it" }
    if (Get-Process mailow -ErrorAction SilentlyContinue) { Fail "mailow.exe did not end" }
} finally {
    Stop-Mailo
}

# A link, as the mailto: handler passes it.
$link = "mailto:someone@example.test?subject=smoke"
Start-Process $launcher -ArgumentList $link
try {
    $program = Wait-Window
    $line = (Get-CimInstance Win32_Process -Filter "ProcessId = $($program.Id)").CommandLine
    if (-not $line.Contains($link)) { Fail "the link did not reach mailo.exe: $line" }
} finally {
    Stop-Mailo
}

# A launcher with no mailo.exe beside it says so, in a console.
$alone = Join-Path $work "mailow.exe"
Copy-Item $launcher $alone
# Not -Wait, which would wait for the console it opens too.
(Start-Process $alone -PassThru).WaitForExit()
Start-Sleep -Seconds 3
$saying = @(Get-CimInstance Win32_Process -Filter "Name = 'cmd.exe'" |
        Where-Object { $_.CommandLine -like "*MAILO_NOT_STARTED*" })
if ($saying.Count -eq 0) { Fail "a launcher that could not start mailo.exe said nothing" }
$saying | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }

# As "Check for mail when quit" writes it (crates/mail-os/src/login_item.rs): uninstalling takes it.
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
Set-ItemProperty $run -Name "mailo watch" -Value "conhost.exe --headless `"$exe`" watch --wait"

Run-Msi "/x"
if (Get-ItemProperty $run -Name "mailo watch" -ErrorAction SilentlyContinue) { Fail "the login item is left after uninstalling" }
foreach ($path in @($exe, $launcher, $shortcut, $handler) + $licences) {
    if (Test-Path $path) { Fail "$path is left after uninstalling" }
}
if (@(Installed).Count -ne 0) { Fail "mailo is still listed as installed" }
Write-Host "windows.ps1: installed, started and uninstalled"
