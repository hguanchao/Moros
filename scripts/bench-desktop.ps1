param(
	[string]$Exe = "D:\Environment\Rust\moros-target\release\moros-desktop.exe",
	[int]$Runs = 3,
	[double]$SettleSeconds = 8,
	[double]$SampleSeconds = 10,
	[switch]$LeaveRunning
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path -LiteralPath $Exe)) {
	throw "Desktop executable not found: $Exe"
}

function Get-DescendantIds([int]$RootPid) {
	$all = Get-CimInstance Win32_Process
	$ids = [System.Collections.Generic.HashSet[int]]::new()
	[void]$ids.Add($RootPid)
	$changed = $true
	while ($changed) {
		$changed = $false
		foreach ($proc in $all) {
			$ppid = [int]$proc.ParentProcessId
			$pidValue = [int]$proc.ProcessId
			if ($ids.Contains($ppid) -and -not $ids.Contains($pidValue)) {
				[void]$ids.Add($pidValue)
				$changed = $true
			}
		}
	}
	return $ids
}

function Stop-Desktop {
	Get-Process -Name "moros-desktop" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
	Start-Sleep -Milliseconds 1200
}

$starts = [System.Collections.Generic.List[double]]::new()
$samples = [System.Collections.Generic.List[object]]::new()
$cores = [Environment]::ProcessorCount

for ($run = 0; $run -lt $Runs; $run++) {
	Stop-Desktop
	$sw = [System.Diagnostics.Stopwatch]::StartNew()
	$started = Start-Process -FilePath $Exe -PassThru
	$deadline = 30.0
	while ($sw.Elapsed.TotalSeconds -lt $deadline) {
		$proc = Get-Process -Name "moros-desktop" -ErrorAction SilentlyContinue | Select-Object -First 1
		if ($null -ne $proc -and $proc.MainWindowHandle -ne 0 -and $proc.Responding) { break }
		Start-Sleep -Milliseconds 25
	}
	$sw.Stop()
	$startMs = [math]::Round($sw.Elapsed.TotalMilliseconds)
	$starts.Add($startMs)
	Write-Host "run $($run + 1): cold_start_window_responsive_ms=$startMs"

	if ($run -eq $Runs - 1) {
		Start-Sleep -Seconds $SettleSeconds
		$root = Get-Process -Name "moros-desktop" -ErrorAction SilentlyContinue | Select-Object -First 1
		if ($null -eq $root) { throw "Process exited before sampling" }
		$firstIds = Get-DescendantIds $root.Id
		$cpuBefore = @{}
		foreach ($id in $firstIds) {
			$gp = Get-Process -Id $id -ErrorAction SilentlyContinue
			if ($null -ne $gp) { $cpuBefore[$id] = $gp.CPU }
		}
		Start-Sleep -Milliseconds ([int]($SampleSeconds * 1000))
		$ids = Get-DescendantIds $root.Id
		$delta = 0.0
		foreach ($id in $ids) {
			$gp = Get-Process -Id $id -ErrorAction SilentlyContinue
			if ($null -ne $gp -and $cpuBefore.ContainsKey($id)) {
				$delta += ($gp.CPU - $cpuBefore[$id])
			}
		}
		$procs = $ids | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue } | Where-Object { $null -ne $_ }
		$workingSet = ($procs | Measure-Object -Property WorkingSet64 -Sum).Sum
		$private = ($procs | Measure-Object -Property PrivateMemorySize64 -Sum).Sum
		$sample = [PSCustomObject]@{
			processes = $procs.Count
			idleCpuAllCoresPct = [math]::Round(($delta / $SampleSeconds) / $cores * 100, 3)
			idleCpuOneCorePct = [math]::Round(($delta / $SampleSeconds) * 100, 2)
			workingSetMB = [math]::Round($workingSet / 1MB, 1)
			privateMB = [math]::Round($private / 1MB, 1)
			sampleSeconds = $SampleSeconds
		}
		$samples.Add($sample)
	}
}

if (-not $LeaveRunning) { Stop-Desktop }

$avgStart = [math]::Round(($starts | Measure-Object -Average).Average)
$sorted = @($starts | Sort-Object)
$medianStart = if ($sorted.Count % 2 -eq 1) { $sorted[[int][math]::Floor($sorted.Count / 2)] } else { [math]::Round(($sorted[$sorted.Count / 2 - 1] + $sorted[$sorted.Count / 2]) / 2) }

$result = [PSCustomObject]@{
	exe = $Exe
	exeSizeMB = [math]::Round((Get-Item -LiteralPath $Exe).Length / 1MB, 2)
	logicalCores = $cores
	coldStartMs = @($starts)
	coldStartAvgMs = $avgStart
	coldStartMedianMs = $medianStart
	idle = $samples[0]
}

$result | ConvertTo-Json -Depth 5
