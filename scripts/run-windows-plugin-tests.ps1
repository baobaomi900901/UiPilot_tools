# Run beside the shipped libtest EXE, or pass -TestExecutable to use a local Windows build.
[CmdletBinding()]
param(
    [string] $TestExecutable,
    [string] $ReportPath,
    [string] $CandidateDirectory
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# Windows PowerShell can bind parameter defaults before it sets the script root.
if (!$PSBoundParameters.ContainsKey('TestExecutable')) {
    $TestExecutable = Join-Path $PSScriptRoot 'UiPilotWindowsTests.exe'
}
if (!$PSBoundParameters.ContainsKey('ReportPath')) {
    $ReportPath = Join-Path $PSScriptRoot 'windows-execution.log'
}
$report = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($ReportPath)
$utf8 = New-Object System.Text.UTF8Encoding($false)
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('uipilot-tests-' + [Guid]::NewGuid().ToString('N').Substring(0, 12))
$exitStatus = 1

function Write-Report([string] $Line) {
    [IO.File]::AppendAllText($report, $Line + [Environment]::NewLine, $utf8)
}

function Invoke-Libtest([string[]] $Arguments, [string] $Archives) {
    $process = New-Object Diagnostics.Process
    try {
        $start = $process.StartInfo
        $start.FileName = $exe
        # All arguments are fixed switches or validated Rust test identifiers without whitespace.
        $start.Arguments = $Arguments -join ' '
        $start.UseShellExecute = $false
        $start.CreateNoWindow = $true
        $start.RedirectStandardOutput = $true
        $start.RedirectStandardError = $true
        $start.WorkingDirectory = $scratch
        foreach ($key in @('TMP', 'TEMP', 'TMPDIR')) { $start.EnvironmentVariables[$key] = $scratch }
        if ($Archives) { $start.EnvironmentVariables['UIPILOT_DESKTOP_CANDIDATES'] = $Archives }
        [void] $process.Start()
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit(180000)) {
            $process.Kill()
            $process.WaitForExit()
            throw 'libtest exceeded the 180-second per-group limit'
        }
        [pscustomobject]@{ Code = $process.ExitCode; Out = $stdout.Result; Err = $stderr.Result }
    } finally {
        $process.Dispose()
    }
}

function Test-DesktopCandidates([string] $Directory, $Discovered) {
    $archives = (Get-Item -LiteralPath $Directory -ErrorAction Stop).FullName
    $case = 'public_plugins::tests::windows_admits_published_desktop_candidates'
    if (!$Discovered.Contains($case)) { throw ("Native archive staging test missing: " + $case) }
    $run = Invoke-Libtest -Arguments @($case, '--ignored', '--exact', '--nocapture', '--test-threads=1') -Archives $archives
    Write-Report $run.Out
    if ($run.Err) { Write-Report $run.Err }
    if ($run.Code -ne 0 -or $run.Out -notmatch '(?m)^test result: ok\. 1 passed; 0 failed; 0 ignored;') {
        throw 'Native Windows archive staging did not pass'
    }
    $wanted = 'clipboard-history', 'notes', 'ocr', 'pomodoro', 'translate'
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    # With --nocapture, libtest can place the first receipt after its test-name prefix.
    $rows = [regex]::Matches($run.Out, '(?m)([a-f0-9]{64})  (com\.uipilot\.([a-z-]+))-([0-9]+\.[0-9]+\.[0-9]+)-desktop-candidate\.uipilot-plugin\r?$')
    foreach ($row in $rows) {
        $plugin = $row.Groups[3].Value
        $id = $row.Groups[2].Value
        $version = $row.Groups[4].Value
        $hash = $row.Groups[1].Value
        $archive = Join-Path $archives ("{0}-{1}-desktop-candidate.uipilot-plugin" -f $id, $version)
        if ($wanted -cnotcontains $plugin -or !$seen.Add($id) -or (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash -ine $hash) {
            throw ("Unexpected native staging receipt: " + $id)
        }
        Write-Report ("STAGED id={0} version={1} sha256={2}" -f $id, $version, $hash)
    }
    if ($seen.Count -ne $wanted.Count) { throw ("Incomplete native archive staging receipts: " + $seen.Count) }
}

try {
    $exe = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TestExecutable)
    $selection = Join-Path $PSScriptRoot 'windows-plugin-test-suites.json'
    if ($report -eq $exe -or $report -eq $selection -or $report -eq $PSCommandPath) {
        throw 'Choose a log path different from the executable, script and selection.'
    }
    [IO.File]::WriteAllText($report, '', $utf8)
    [void] [IO.Directory]::CreateDirectory($scratch)
    Write-Report ("Start UTC: " + [DateTime]::UtcNow.ToString('o'))
    Write-Report ("OS: " + [Environment]::OSVersion + " | 64-bit OS: " + [Environment]::Is64BitOperatingSystem + " | PowerShell: " + $PSVersionTable.PSVersion)
    foreach ($path in @($exe, $PSCommandPath, $selection)) {
        $digest = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        Write-Report ("SHA256 " + $digest + "  " + [IO.Path]::GetFileName($path))
    }

    $discovery = Invoke-Libtest @('--list', '--format', 'terse')
    if ($discovery.Code -ne 0) { throw ("--list failed: " + $discovery.Code + " " + $discovery.Err) }
    $available = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($match in [regex]::Matches($discovery.Out, '(?m)^([^\r\n]+): test\r?$')) {
        if (!$available.Add($match.Groups[1].Value)) { throw ("Duplicate in --list: " + $match.Groups[1].Value) }
    }
    if ($available.Count -eq 0) { throw '--list did not discover any tests' }
    Write-Report ("--list discovered " + $available.Count + " tests in the executable.")
    if ($CandidateDirectory) { Test-DesktopCandidates $CandidateDirectory $available }
    $configuration = Get-Content -LiteralPath $selection -Raw | ConvertFrom-Json
    $groups = @($configuration)
    if ($groups.Count -eq 0) { throw 'No test groups configured' }
    $selected = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $passed = 0
    $failedGroups = 0
    foreach ($group in $groups) {
        $prefix = $group.module + '::'
        if ($group.PSObject.Properties['cases']) {
            $names = @($group.cases | ForEach-Object { $prefix + $_ })
        } else {
            $names = @($available | Where-Object { $_.StartsWith($prefix, [StringComparison]::Ordinal) } | Sort-Object)
        }
        try {
            if (!$names.Count) { throw ("No tests match " + $prefix) }
            foreach ($name in $names) {
                if ($name -cnotmatch '^\w+(?:::\w+)+$' -or !$available.Contains($name)) { throw ("Missing or invalid test: " + $name) }
                if (!$selected.Add($name)) { throw ("Overlapping selection: " + $name) }
            }
            $heading = $group.module + " (" + $names.Count + " discovered)"
            Write-Host $heading
            Write-Report $heading
            $run = Invoke-Libtest (@('--exact', '--test-threads=1', '--format', 'pretty', '--color', 'never') + $names)
            Write-Report ($run.Out.TrimEnd())
            if ($run.Err) { Write-Report ($run.Err.TrimEnd()) }
            if ($run.Code -ne 0) { throw ("libtest exit code " + $run.Code) }
            $actual = @([regex]::Matches($run.Out, '(?m)^test (\w+(?:::\w+)+) \.\.\. ok\r?$') | ForEach-Object { $_.Groups[1].Value })
            if ($actual.Count -ne $names.Count -or @(Compare-Object $names $actual -CaseSensitive).Count) {
                throw 'Successful case names do not match the discovered selection'
            }
            $summary = '(?m)^test result: ok\. ' + $names.Count + ' passed; 0 failed; 0 ignored;'
            if ($run.Out -notmatch $summary) { throw 'Missing or incorrect libtest summary' }
            $passed += $actual.Count
        } catch {
            $failedGroups++
            Write-Report ("FAIL " + $group.module + ": " + $_.Exception.Message)
        }
    }
    if ($failedGroups) { throw ("Failed groups: " + $failedGroups + ". Verified passes in other groups: " + $passed) }
    Write-Report ("PASS: " + $passed + " selected tests passed in " + $groups.Count + " groups.")
    $exitStatus = 0
} catch {
    $failure = "FAIL: " + $_.Exception.Message
    [Console]::Error.WriteLine($failure)
    if ([IO.Directory]::Exists($scratch)) { Write-Report $failure }
} finally {
    if ([IO.Directory]::Exists($scratch)) { [IO.Directory]::Delete($scratch, $true) }
}
Write-Host ("Report: " + $report)
exit $exitStatus
