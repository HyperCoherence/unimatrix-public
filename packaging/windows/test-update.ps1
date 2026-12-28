# Installs UniMatrix, starts the App and the Bridge Service beside the Task Hub,
# and installs it again over them, twice. Each program has to close when asked,
# not be ended, and run again afterwards, the Task Hub as its service. The
# release workflow runs it on the Windows runner:
#   pwsh packaging\windows\test-update.ps1 target\installer\UniMatrix-Setup-0.1.0-x64.exe
param([Parameter(Mandatory)] [string] $Installer)
$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:ProgramFiles 'UniMatrix'
$logs = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [IO.Path]::GetTempPath() }
$script:round = 0

function Install {
    $script:round++
    $log = Join-Path $logs "install-$($script:round).log"
    $setup = Start-Process $Installer "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /COMPONENTS=app,bridge,hub /LOG=`"$log`"" -PassThru
    # Not Start-Process -Wait, which would wait for the programs it starts too.
    $setup.WaitForExit()
    $said = @(Select-String -Path $log -Pattern 'Closed |Ended |Starting |Could not ' | ForEach-Object { $_.Line })
    $said | ForEach-Object { "  $_" }
    if ($setup.ExitCode) { throw "The installer exited with $($setup.ExitCode), see $log" }
    if ($said -match 'Ended unimatrix-(app|bridge)') { throw 'The App or the Bridge Service did not close when asked' }
    if ($said -match 'Could not') { throw 'The installer could not close the programs' }
}

function Program($name) {
    $path = Join-Path $dir "$name.exe"
    @(Get-CimInstance Win32_Process -Filter "Name = '$name.exe'" | Where-Object ExecutablePath -eq $path)
}

function WaitFor($name) {
    for ($i = 0; $i -lt 60; $i++) {
        $found = Program $name
        if ($found.Count -eq 1) { return $found[0] }
        Start-Sleep -Milliseconds 500
    }
    throw "$name is not running"
}

function Hub {
    $service = Get-CimInstance Win32_Service -Filter "Name = 'UniMatrixHub'"
    if ($service.State -ne 'Running') { throw "The Task Hub's service is $($service.State)" }
    $service.ProcessId
}

function StartedAgain($name, $before) {
    $after = WaitFor $name
    if ($after.ProcessId -eq $before.ProcessId) { throw "$name was not started again" }
    $after
}

try {
    "Install"
    Install
    $hub = Hub
    Start-Process (Join-Path $dir 'unimatrix-app.exe')
    Start-Process (Join-Path $dir 'unimatrix-bridge.exe')
    $app = WaitFor 'unimatrix-app'
    $bridge = WaitFor 'unimatrix-bridge'

    # The second time, the programs are the ones the installer started.
    foreach ($time in 1, 2) {
        Start-Sleep 5
        "Update $time"
        Install
        $app = StartedAgain 'unimatrix-app' $app
        $bridge = StartedAgain 'unimatrix-bridge' $bridge
        $next = Hub
        if ($next -eq $hub) { throw 'The Task Hub was not started again' }
        $hub = $next
    }
    "Every program was updated while it ran and started again"
} finally {
    foreach ($name in 'unimatrix-app', 'unimatrix-bridge') { Program $name | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } }
    Stop-Service UniMatrixHub -ErrorAction SilentlyContinue
}
