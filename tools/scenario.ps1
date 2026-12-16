# Dev tool: launch claude-term, replay a synthetic multi-agent session, screenshot the app window only.
# usage: scenario.ps1 -Out C:\path\name   (writes name-1.png, name-2.png)
param([string]$Out = "$env:TEMP\ct-shots\run", [string]$Exe = "C:\terminal\target\debug\claude-term.exe")
. "$PSScriptRoot\replay.ps1"
New-Item -ItemType Directory (Split-Path $Out) -Force | Out-Null
Remove-Item "$env:TEMP\claude-term" -Recurse -Force -EA SilentlyContinue
$p = Start-Process $Exe -PassThru
$dir = $null
for ($i = 0; $i -lt 60 -and !$dir; $i++) { Start-Sleep -Milliseconds 100; $dir = (Get-ChildItem "$env:TEMP\claude-term" -Directory -EA SilentlyContinue | Select -First 1).FullName }
Start-Sleep 3
$f = "$dir\events\1.jsonl"; New-Item -ItemType Directory "$dir\events" -Force | Out-Null
$sid = "s1"
Send-Ev @{hook_event_name="SessionStart";session_id=$sid;cwd="C:\terminal"} $f
Send-Ev @{hook_event_name="UserPromptSubmit";session_id=$sid;prompt="Audit the whole auth module, find bugs, and write tests for the token refresh flow"} $f
foreach ($d in @(@("Explore","map auth module files"),@("general-purpose","write token refresh tests"),@("code-reviewer","review session handling"))) {
  Send-Ev @{hook_event_name="PreToolUse";session_id=$sid;tool_name="Agent";tool_input=@{subagent_type=$d[0];description=$d[1];prompt="x"}} $f }
Send-Ev @{hook_event_name="SubagentStart";session_id=$sid;agent_id="aaa111";agent_type="Explore"} $f
Send-Ev @{hook_event_name="SubagentStart";session_id=$sid;agent_id="bbb222";agent_type="general-purpose"} $f
Send-Ev @{hook_event_name="SubagentStart";session_id=$sid;agent_id="ccc333";agent_type="code-reviewer"} $f
Send-Ev @{hook_event_name="PreToolUse";session_id=$sid;agent_id="aaa111";agent_type="Explore";tool_name="Grep";tool_input=@{pattern="refreshToken"}} $f
Send-Ev @{hook_event_name="PreToolUse";session_id=$sid;agent_id="aaa111";agent_type="Explore";tool_name="Read";tool_input=@{file_path="C:\proj\src\auth\session.ts"}} $f
Send-Ev @{hook_event_name="PreToolUse";session_id=$sid;agent_id="bbb222";agent_type="general-purpose";tool_name="Write";tool_input=@{file_path="C:\proj\tests\refresh.test.ts"}} $f
Send-Ev @{hook_event_name="PermissionRequest";session_id=$sid;agent_id="bbb222";agent_type="general-purpose";tool_name="Bash";tool_input=@{command="npm test -- refresh"}} $f
Send-Ev @{hook_event_name="PreToolUse";session_id=$sid;agent_id="ccc333";agent_type="code-reviewer";tool_name="Read";tool_input=@{file_path="C:\proj\src\auth\middleware.ts"}} $f
Send-Ev @{hook_event_name="SubagentStop";session_id=$sid;agent_id="ccc333";agent_type="code-reviewer";last_assistant_message="Found 2 issues: session cookie lacks SameSite, and refresh race in middleware."} $f
Start-Sleep 2
& "$PSScriptRoot\shot.ps1" -ProcId $p.Id -Out "$Out-1.png"
$p.Kill()
