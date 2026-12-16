# Dev tool: drive a real scuttle window via the dev automation channel (SCUTTLE_DEV).
# Provides helpers; dot-source it.  Only ever talks to our own processes, never synthesizes global input.
# Test runs use an isolated state dir (SCUTTLE_HOME) and their own daemon (started with --dev), so they can
# never touch a real scuttle daemon or its sessions.
$global:Exe  = "C:\terminal\target\debug\scuttle.exe"
$global:Ct   = "C:\terminal\target\debug\scut.exe"
$global:CtHome = "$env:TEMP\ct-dev-home"

function Get-RunDir { (Get-ChildItem "$global:CtHome\run" -Directory -EA SilentlyContinue | Sort LastWriteTime | Select -Last 1).FullName }

function Stop-Term {
  Get-CimInstance Win32_Process -Filter "Name='scuttle.exe'" -EA SilentlyContinue |
    ? { $_.CommandLine -match '--daemon.*--dev' -or ($global:Proc -and $_.ProcessId -eq $global:Proc.Id) } |
    % { Stop-Process -Id $_.ProcessId -Force -EA SilentlyContinue }
}

# Fresh: wipe state, start window (+ new daemon).  -Reattach: keep the running daemon, open a new window on it.
function Start-Term([switch]$Reattach) {
  if (-not $Reattach) { Stop-Term; Start-Sleep -Milliseconds 500; Remove-Item $global:CtHome -Recurse -Force -EA SilentlyContinue }
  $env:SCUTTLE_DEV = "1"; $env:SCUTTLE_HOME = $global:CtHome
  $psi = New-Object System.Diagnostics.ProcessStartInfo; $psi.FileName = $global:Exe; $psi.UseShellExecute = $true
  $global:Proc = [System.Diagnostics.Process]::Start($psi)
  $global:Dir = $null
  for ($i = 0; $i -lt 100 -and !$global:Dir; $i++) { Start-Sleep -Milliseconds 100; $global:Dir = Get-RunDir }
  Start-Sleep 3
  $global:Proc
}

# Graceful window close (= detach). The daemon and its shells must keep running.
function Close-Term {
  Add-Type -EA SilentlyContinue @"
using System; using System.Runtime.InteropServices;
public class WMClose { [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l); }
"@
  $h = (Get-Process -Id $global:Proc.Id -EA SilentlyContinue).MainWindowHandle
  [void][WMClose]::PostMessage($h, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
  $t0 = Get-Date; while ((Get-Process -Id $global:Proc.Id -EA SilentlyContinue) -and ((Get-Date) - $t0).TotalSeconds -lt 8) { Start-Sleep -Milliseconds 200 }
  -not (Get-Process -Id $global:Proc.Id -EA SilentlyContinue)
}

function Daemon-Alive { [bool](Get-CimInstance Win32_Process -Filter "Name='scuttle.exe'" -EA SilentlyContinue | ? { $_.CommandLine -match '--daemon.*--dev' }) }

function Ctl { if (!$global:Dir) { $global:Dir = Get-RunDir }; $env:SCUTTLE_DIR = $global:Dir; $env:SCUTTLE_PANE = "0"; & $global:Ct ctl @args | Out-Null }
function Dump([string]$name) { $f = "$env:TEMP\ct-shots\$name.txt"; Remove-Item $f -EA SilentlyContinue; Ctl dump $f; Start-Sleep -Milliseconds 700; Get-Content $f -Raw }
function Shot([string]$name) { $f = "$env:TEMP\ct-shots\$name.png"; Remove-Item $f -EA SilentlyContinue; Ctl shot $f; $last = -1; for ($i=0; $i -lt 60; $i++) { Start-Sleep -Milliseconds 300; if (Test-Path $f) { $len = (Get-Item $f).Length; if ($len -gt 0 -and $len -eq $last) { return "saved $f ($len bytes)" }; $last = $len } }; "SHOT FAILED" }
