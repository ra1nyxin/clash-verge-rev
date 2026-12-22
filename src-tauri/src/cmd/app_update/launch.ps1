$ErrorActionPreference = 'Stop'
$installer = $env:CV_INSTALLER
# On UAC cancellation the caller still owns the temporary directory.
$child = Start-Process -FilePath $installer -ArgumentList '/P','/UPDATE','/R','/WAITFORVERGE' -Verb RunAs -PassThru
try {
    [Console]::WriteLine('started')
    $child.WaitForExit()
} finally {
    Remove-Item -LiteralPath $installer -Force
    [IO.Directory]::Delete([IO.Path]::GetDirectoryName($installer))
}
