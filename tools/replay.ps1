# Dev tool: feed synthetic hook events to a running claude-term pane.
# dot-source then call Send-Ev. Requires $script:EvFile.
function Send-Ev([hashtable]$p, [string]$file) {
  $line = (@{ pane = 1; p = $p } | ConvertTo-Json -Compress -Depth 6)
  Add-Content -Path $file -Value $line -Encoding utf8
}
