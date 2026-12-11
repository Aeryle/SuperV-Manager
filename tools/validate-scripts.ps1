# Static validation of the embedded PowerShell scripts.
#
# Hyper-V cmdlets cannot be exercised without administrative rights and real
# virtual machines, but their names and parameters can be checked on any
# machine with the Hyper-V module installed. This script parses each script,
# then verifies that every command exists and every parameter is one that
# command really accepts.
#
# Run directly:   powershell -File tools\validate-scripts.ps1
# The test suite injects $SvmScripts (name -> source) and evaluates the rest.

if (-not $SvmScripts) {
    $root = Join-Path (Split-Path -Parent $PSScriptRoot) 'src\backend\scripts'
    $SvmScripts = @{}
    foreach ($file in Get-ChildItem -LiteralPath $root -Filter *.ps1) {
        $SvmScripts[$file.Name] = [IO.File]::ReadAllText($file.FullName)
    }
}

$problems = New-Object System.Collections.ArrayList
$checkedCommands = 0
$checkedParameters = 0
$missingModules = @{}

# Every function defined by any of the scripts.
$defined = @{}
$parsed = @{}
foreach ($name in $SvmScripts.Keys) {
    $tokens = $null
    $errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseInput($SvmScripts[$name], [ref]$tokens, [ref]$errors)
    foreach ($e in $errors) { [void]$problems.Add("${name}:$($e.Extent.StartLineNumber): syntax error: $($e.Message)") }
    $parsed[$name] = $ast
    foreach ($fn in $ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $true)) {
        $defined[$fn.Name] = $true
    }
}

foreach ($name in $parsed.Keys) {
    $commands = $parsed[$name].FindAll({ param($n) $n -is [System.Management.Automation.Language.CommandAst] }, $true)
    foreach ($command in $commands) {
        $commandName = $command.GetCommandName()
        if (-not $commandName) { continue }          # & $variable, & { ... }
        if ($defined.ContainsKey($commandName)) { continue }
        $line = $command.Extent.StartLineNumber

        # Commands inside a remote script block run in the guest; they are
        # core cmdlets and resolve the same way here.
        $info = Get-Command -Name $commandName -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $info) {
            if ($commandName -match '^(Get|Set|Add|Remove|New|Enable|Disable)-VM' -or $commandName -match '-VHD$') {
                $missingModules['Hyper-V'] = $true
            } else {
                [void]$problems.Add("${name}:${line}: unknown command '$commandName'")
            }
            continue
        }
        $checkedCommands++
        if ($info.CommandType -eq 'Alias') { $info = $info.ResolvedCommand }
        if ($info.CommandType -notin @('Cmdlet', 'Function')) { continue }   # native executables
        $parameters = $info.Parameters
        if (-not $parameters) { continue }

        foreach ($element in $command.CommandElements) {
            if ($element -isnot [System.Management.Automation.Language.CommandParameterAst]) { continue }
            $parameterName = $element.ParameterName
            $checkedParameters++
            if ($parameters.ContainsKey($parameterName)) { continue }
            # PowerShell also accepts unambiguous prefixes and aliases.
            $matches = @($parameters.Keys | Where-Object { $_ -like "$parameterName*" })
            $aliased = @($parameters.Values | Where-Object { $_.Aliases -contains $parameterName })
            if ($matches.Count -eq 1 -or $aliased.Count -ge 1) { continue }
            [void]$problems.Add("${name}:${line}: '$commandName' has no parameter '-$parameterName'")
        }
    }
}

foreach ($module in $missingModules.Keys) {
    [void]$problems.Add("the $module PowerShell module is not installed, so its cmdlets could not be validated")
}

"checked $checkedCommands command invocations and $checkedParameters parameters in $($SvmScripts.Count) scripts"
if ($problems.Count -gt 0) {
    $problems | ForEach-Object { "PROBLEM: $_" }
    exit 1
}
"OK"
exit 0
