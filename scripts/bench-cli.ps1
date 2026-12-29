param(
    [string]$Exe = "D:\Environment\Rust\moros-target\release\moros.exe",
    [int]$Runs = 5
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path -LiteralPath $Exe)) {
    throw "CLI executable not found: $Exe. Build it with: cargo build --release -p moros-cli"
}

function Measure-CliCommand {
    param([string]$Arguments)
    $startInfo = [System.Diagnostics.ProcessStartInfo]::new()
    $startInfo.FileName = $Exe
    $startInfo.Arguments = $Arguments
    $startInfo.WorkingDirectory = (Get-Location).Path
    $startInfo.UseShellExecute = $false
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $startInfo.CreateNoWindow = $true

    $watch = [System.Diagnostics.Stopwatch]::StartNew()
    $process = [System.Diagnostics.Process]::Start($startInfo)
    $stdout = $process.StandardOutput.ReadToEndAsync()
    $stderr = $process.StandardError.ReadToEndAsync()
    $process.WaitForExit()
    $watch.Stop()
    $null = $stdout.GetAwaiter().GetResult()
    $null = $stderr.GetAwaiter().GetResult()
    return [math]::Round($watch.Elapsed.TotalMilliseconds, 1)
}

function Get-Stats {
    param([double[]]$Values)
    if ($Values.Count -eq 0) { return $null }
    $sorted = $Values | Sort-Object
    $middle = [int][math]::Floor($sorted.Count / 2)
    $median = if ($sorted.Count % 2 -eq 1) { $sorted[$middle] } else { ($sorted[$middle - 1] + $sorted[$middle]) / 2 }
    [ordered]@{
        runs = @($Values)
        avgMs = [math]::Round(($Values | Measure-Object -Average).Average, 1)
        medianMs = [math]::Round($median, 1)
        minMs = [math]::Round(($Values | Measure-Object -Minimum).Minimum, 1)
        maxMs = [math]::Round(($Values | Measure-Object -Maximum).Maximum, 1)
    }
}

$versionTimes = @()
$helpTimes = @()
$doctorTimes = @()
for ($i = 0; $i -lt $Runs; $i++) {
    $versionTimes += Measure-CliCommand -Arguments "--version"
    $helpTimes += Measure-CliCommand -Arguments "--help"
    $doctorTimes += Measure-CliCommand -Arguments "doctor"
}

$result = [ordered]@{
    exe = $Exe
    exeSizeMB = [math]::Round((Get-Item -LiteralPath $Exe).Length / 1MB, 2)
    runs = $Runs
    version = Get-Stats -Values $versionTimes
    help = Get-Stats -Values $helpTimes
    doctor = Get-Stats -Values $doctorTimes
}
$result | ConvertTo-Json -Depth 6