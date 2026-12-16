# Dev tool: stop any running test instance, then build. Prints only errors + final status.
Get-Process claude-term -EA SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:USERPROFILE\toolchains\winlibs\mingw64\bin;$env:PATH"
Set-Location "$PSScriptRoot\.."
$out = cargo build 2>&1
$err = $out | Select-String -Pattern "^(error|warning: unused (variable|import|mut)|warning: (field|method|function|struct|variant))" -Context 0,10
if ($err) { $err | Out-String }
if ($LASTEXITCODE -eq 0) { "BUILD OK" } else { "BUILD FAILED" }
