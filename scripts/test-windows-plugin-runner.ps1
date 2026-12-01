# Exercise discovery and failure reporting using a local Rust libtest without launching UiPilot.
[CmdletBinding()]
param([string] $Rustc = 'rustc')
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('runner control ' + [Guid]::NewGuid().ToString('N'))
[void] [IO.Directory]::CreateDirectory($root)
try {
    $runner = Join-Path $root 'run-windows-plugin-tests.ps1'
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'run-windows-plugin-tests.ps1') -Destination $runner
    $source = Join-Path $root 'suite.rs'
    $exe = Join-Path $root 'control.exe'
    $report = Join-Path $root 'report.log'
    $selection = Join-Path $root 'windows-plugin-test-suites.json'
    @'
mod checks {
    #[test] fn directory_is_isolated() {
        assert_eq!(std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap(),
                   std::fs::canonicalize(std::env::temp_dir()).unwrap());
    }
    #[test] fn nested_failure() { panic!("expected control failure"); }
    #[test] #[ignore] fn ignored_case() {}
}
mod public_plugins { mod tests {
    #[test] #[ignore] fn windows_admits_published_desktop_candidates() {
        let root = std::path::PathBuf::from(std::env::var_os("UIPILOT_DESKTOP_CANDIDATES").unwrap());
        for entry in std::fs::read_dir(root).unwrap() {
            let filename = entry.unwrap().file_name();
            println!("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  {}", filename.to_str().unwrap());
        }
    }
} }
'@ | Set-Content -LiteralPath $source -Encoding ascii
    & $Rustc --test $source -o $exe
    if ($LASTEXITCODE -ne 0) { throw 'Failed to build libtest control' }

    $scenarios = @(
        @('directory_is_isolated', 0, 'PASS: 1 selected tests passed'),
        @('nested_failure', 1, 'libtest exit code'),
        @('ignored_case', 1, 'Successful case names do not match'),
        @('missing_case', 1, 'Missing or invalid test')
    )
    foreach ($scenario in $scenarios) {
        $caseName, $code, $observation = $scenario
        ('[{"module":"checks","cases":["' + $caseName + '"]}]') | Set-Content -LiteralPath $selection -Encoding ascii
        & $runner -TestExecutable $exe -ReportPath $report
        $log = Get-Content -LiteralPath $report -Raw
        if ($LASTEXITCODE -ne $code -or !$log.Contains('--list discovered 4 tests') -or !$log.Contains($observation)) {
            throw ("Unexpected control result for " + $caseName + ": " + $log)
        }
    }
    $archives = Join-Path $root 'shared archives'
    [void] [IO.Directory]::CreateDirectory($archives)
    foreach ($name in 'clipboard-history', 'notes', 'ocr', 'pomodoro', 'translate') {
        $archive = Join-Path $archives ("com.uipilot.{0}-1.2.3-desktop-candidate.uipilot-plugin" -f $name)
        [IO.File]::WriteAllBytes($archive, [Text.Encoding]::ASCII.GetBytes('abc'))
    }
    '[{"module":"checks","cases":["directory_is_isolated"]}]' | Set-Content -LiteralPath $selection -Encoding ascii
    & $runner -TestExecutable $exe -ReportPath $report -CandidateDirectory $archives
    if ($LASTEXITCODE -ne 0 -or @(Select-String -LiteralPath $report -Pattern '^STAGED id=').Count -ne 5) {
        throw 'The five native staging receipts were not retained.'
    }
    # Match the shipped .cmd: a fresh Windows PowerShell process gets only the archive directory.
    Copy-Item -LiteralPath $exe -Destination (Join-Path $root 'UiPilotWindowsTests.exe')
    & powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File $runner -CandidateDirectory $archives
    $defaultReport = Join-Path $root 'windows-execution.log'
    if ($LASTEXITCODE -ne 0 -or !(Get-Content -LiteralPath $defaultReport -Raw).Contains('PASS: 1 selected tests passed')) {
        throw 'Windows PowerShell failed to find the test program or report beside the script.'
    }
    [IO.File]::WriteAllText($archive, 'different bytes')
    & $runner -TestExecutable $exe -ReportPath $report -CandidateDirectory $archives
    if ($LASTEXITCODE -eq 0 -or !(Get-Content -LiteralPath $report -Raw).Contains('Unexpected native staging receipt')) {
        throw 'Changed archive bytes did not invalidate the staging receipt.'
    }
    Write-Host 'PASS: discovery, isolated working directory, failures, ignored and missing cases'
} finally {
    [IO.Directory]::Delete($root, $true)
}
