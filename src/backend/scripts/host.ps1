# Super-V Manager PowerShell host.
#
# Runs for the lifetime of one pooled session. The application sends one
# request per line on stdin and reads one or more reply lines on stdout:
#
#   request:  <id> <function> <base64(utf8 json arguments)>
#   reply:    @@svm <id> p <base64 json {pct, msg}>     progress (0..n times)
#             @@svm <id> r <base64 json result>         success
#             @@svm <id> e <base64 json {message}>      failure
#
# Payloads are base64 so the console code page can never corrupt them.

$ErrorActionPreference = 'Stop'
$svmIn = [Console]::In
$svmOut = [Console]::Out

function Send-SvmReply($id, $kind, $payload) {
    $json = ConvertTo-Json -InputObject $payload -Depth 12 -Compress
    if ($null -eq $json) { $json = 'null' }
    $b64 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($json))
    $svmOut.WriteLine("@@svm $id $kind $b64")
    $svmOut.Flush()
}

function Get-SvmErrorMessage($err) {
    $ex = $err.Exception
    for ($i = 0; $i -lt 10 -and $ex; $i++) {
        if ($ex -is [System.Management.Automation.ActionPreferenceStopException] -and
            $ex.ErrorRecord -and $ex.ErrorRecord.Exception) {
            $ex = $ex.ErrorRecord.Exception
            continue
        }
        $isWrapper = ($ex -is [System.Management.Automation.MethodInvocationException]) -or
                     ($ex -is [System.Management.Automation.CmdletInvocationException]) -or
                     ($ex -is [System.Reflection.TargetInvocationException]) -or
                     ($ex -is [System.AggregateException])
        if ($isWrapper -and $ex.InnerException) {
            $ex = $ex.InnerException
            continue
        }
        break
    }
    if ($ex -and $ex.Message) { return "$($ex.Message)".Trim() }
    return "$err".Trim()
}

$svmRunspace = [runspacefactory]::CreateRunspace()
$svmRunspace.ThreadOptions = 'ReuseThread'
$svmRunspace.Open()

try {
    # The second line of input is the function library.
    $libB64 = $svmIn.ReadLine()
    $lib = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($libB64))
    $ps = [powershell]::Create()
    $ps.Runspace = $svmRunspace
    [void]$ps.AddScript($lib)
    [void]$ps.Invoke()
    if ($ps.Streams.Error.Count -gt 0) { throw $ps.Streams.Error[0] }
    $ps.Dispose()
    Send-SvmReply 0 'r' @{ ready = $true; version = $PSVersionTable.PSVersion.ToString() }
} catch {
    Send-SvmReply 0 'e' @{ message = (Get-SvmErrorMessage $_) }
    exit 1
}

while ($true) {
    $line = $svmIn.ReadLine()
    if ($null -eq $line) { break }
    if ($line.Length -eq 0) { continue }
    $parts = $line.Split(' ', 3)
    $id = $parts[0]
    $ps = $null
    try {
        if ($parts.Count -lt 3) { throw 'Malformed request.' }
        $function = $parts[1]
        if ($function -notmatch '^Svm-[A-Za-z]+$') { throw "Unknown function '$function'." }
        $json = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($parts[2]))
        $arguments = ConvertFrom-Json -InputObject $json

        $ps = [powershell]::Create()
        $ps.Runspace = $svmRunspace
        [void]$ps.AddCommand($function).AddArgument($arguments)
        $async = $ps.BeginInvoke()

        $seen = 0
        $lastSent = ''
        while (-not $async.AsyncWaitHandle.WaitOne(120)) {
            $count = $ps.Streams.Progress.Count
            if ($count -gt $seen) {
                $seen = $count
                $record = $ps.Streams.Progress[$count - 1]
                $msg = "$($record.Activity)"
                if ($record.StatusDescription) { $msg = "$msg - $($record.StatusDescription)" }
                $key = "$($record.PercentComplete)|$msg"
                if ($key -ne $lastSent) {
                    $lastSent = $key
                    Send-SvmReply $id 'p' @{ pct = [int]$record.PercentComplete; msg = $msg }
                }
            }
        }
        $output = $ps.EndInvoke($async)

        # A function's result is its last output object, and only plain data
        # is accepted: stray cmdlet output must never be serialized.
        $result = $null
        if ($output.Count -gt 0) {
            $last = $output[$output.Count - 1]
            if ($null -ne $last) {
                $base = $last.PSObject.BaseObject
                if ($base -is [System.Collections.IDictionary] -or $base -is [string] -or
                    $base -is [valuetype] -or $base -is [array]) {
                    $result = $base
                }
            }
        }
        Send-SvmReply $id 'r' $result
    } catch {
        Send-SvmReply $id 'e' @{ message = (Get-SvmErrorMessage $_) }
    } finally {
        if ($ps) { $ps.Dispose() }
    }
}
