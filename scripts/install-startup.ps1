#requires -Version 5.1
[CmdletBinding(DefaultParameterSetName = 'Install')]
param(
    [Parameter(ParameterSetName = 'Install')]
    [string]$ExePath,
    [Parameter(Mandatory, ParameterSetName = 'Uninstall')]
    [switch]$Uninstall,
    [Parameter(Mandatory, ParameterSetName = 'Status')]
    [switch]$Status
)

$ErrorActionPreference = 'Stop'
$account = [Security.Principal.WindowsIdentity]::GetCurrent()
$taskName = "Caelestia Win - $($account.User.Value)"
$shortcut = Join-Path ([Environment]::GetFolderPath('Startup')) 'CaelestiaWinShell.lnk'
$task = Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue
$hasLink = Test-Path -LiteralPath $shortcut

if ($Status) {
    if ($task) {
        [pscustomobject]@{ Method = 'Logon task'; State = $task.State; Target = $task.Actions[0].Execute }
    }
    if ($hasLink) {
        $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
        [pscustomobject]@{ Method = 'Startup shortcut'; State = 'Installed'; Target = $link.TargetPath }
    }
    if (-not $task -and -not $hasLink) { Write-Output 'Caelestia startup is not installed.' }
    return
}

if ($Uninstall) {
    if ($task) { Unregister-ScheduledTask -TaskName $taskName -TaskPath '\' -Confirm:$false }
    if ($hasLink) { Remove-Item -LiteralPath $shortcut }
    Write-Output 'Caelestia startup is disabled for this account.'
    return
}

if (-not $ExePath) {
    $root = Split-Path -Parent $PSScriptRoot
    $ExePath = Join-Path $root 'caelestia-shell.exe'
    if (-not (Test-Path -LiteralPath $ExePath -PathType Leaf)) {
        $ExePath = Join-Path $root 'target\release\caelestia-shell.exe'
    }
}
if (-not (Test-Path -LiteralPath $ExePath -PathType Leaf)) {
    throw "Missing $ExePath. Extract the release ZIP or run 'cargo build --release --locked' first."
}
$exe = (Get-Item -LiteralPath $ExePath).FullName
$workingDir = Split-Path -Parent $exe

try {
    $action = New-ScheduledTaskAction -Execute $exe -WorkingDirectory $workingDir
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User $account.Name
    $principal = New-ScheduledTaskPrincipal -UserId $account.Name -LogonType Interactive -RunLevel Limited
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
    $null = Register-ScheduledTask -TaskName $taskName -TaskPath '\' -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Description 'Start Caelestia Win when this user signs in.' -Force
} catch {
    # Some Windows policies disallow creating tasks as a standard user.
    # Avoid creating a second startup entry if updating an existing task failed.
    if ($task) { throw }
    Write-Warning "Could not register a logon task ($($_.Exception.Message)). Using the per-user Startup folder."
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
    $link.TargetPath = $exe
    $link.WorkingDirectory = $workingDir
    $link.Description = 'Caelestia Win'
    $link.Save()
    Write-Output "Installed startup shortcut for $exe"
    return
}
if ($hasLink) { Remove-Item -LiteralPath $shortcut }
Write-Output "Enabled automatic startup at sign-in for $exe"
