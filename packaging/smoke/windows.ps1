# Install mailo's MSI, start it, and uninstall it. As an administrator, on a Windows that is
# thrown away afterwards.
#
#   ./packaging/smoke/windows.ps1 -Msi <file> -Version <mailo version>
#
# What it proves: the MSI installs and uninstalls without an error, the program runs, and started
# with no account it opens a window and is alive some seconds later. SmartScreen is not tried.
param(
    [Parameter(Mandatory)][string]$Msi,
    [Parameter(Mandatory)][string]$Version
)

$ErrorActionPreference = "Stop"
$Msi = (Resolve-Path $Msi).Path
$exe = Join-Path $env:ProgramFiles "mailo\mailo.exe"
$shortcut = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\mailo.lnk"
$handler = "HKLM:\SOFTWARE\Classes\mailo.mailto\shell\open\command"
$work = New-Item -ItemType Directory -Path (Join-Path $env:TEMP "mailo-smoke-$PID")

function Fail($why) { throw "windows.ps1: $why" }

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
foreach ($path in $exe, $shortcut, $handler) {
    if (-not (Test-Path $path)) { Fail "$path is not there" }
}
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

# This machine has the Visual C++ runtime and a person's may not: the program asks for none.
$bytes = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($exe))
if ($bytes -match "(?i)VCRUNTIME140[_0-9]*\.dll") { Fail "it needs $($Matches[0])" }

# With -NoNewWindow no console window is made, so a main window is mailo's own.
$out = Join-Path $work "out.log"
$err = Join-Path $work "err.log"
$program = Start-Process $exe -PassThru -NoNewWindow -RedirectStandardOutput $out -RedirectStandardError $err
try {
    $shown = $false
    foreach ($second in 1..90) {
        Start-Sleep -Seconds 1
        $program.Refresh()
        if ($program.HasExited) { Fail "it ended with $($program.ExitCode) before showing a window" }
        if ($program.MainWindowHandle -ne [IntPtr]::Zero) { $shown = $true; break }
    }
    if (-not $shown) { Fail "no window after 90 seconds" }
    Start-Sleep -Seconds 10
    $program.Refresh()
    if ($program.HasExited) { Fail "it ended with $($program.ExitCode) after showing its window" }
    if (Select-String -Path $err -Pattern "panicked" -Quiet) { Fail "it panicked" }
} finally {
    if (-not $program.HasExited) { $program.Kill(); $program.WaitForExit() }
    Get-Content $err
}

Run-Msi "/x"
foreach ($path in $exe, $shortcut, $handler) {
    if (Test-Path $path) { Fail "$path is left after uninstalling" }
}
if (@(Installed).Count -ne 0) { Fail "mailo is still listed as installed" }
Write-Host "windows.ps1: installed, started and uninstalled"
