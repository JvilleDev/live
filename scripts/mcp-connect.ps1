# Register the running app's MCP server with Claude Code (user scope).
#   .\scripts\mcp-connect.ps1          shows the command
#   .\scripts\mcp-connect.ps1 -Apply   runs it
# The app must have been launched once: it writes the URL and token to %APPDATA%\Live\mcp.json.
param([switch]$Apply)

$file = Join-Path $env:APPDATA 'Live\mcp.json'
if (-not (Test-Path $file)) { Write-Error "Not found: $file. Start Live first."; exit 1 }
$m = Get-Content $file -Raw | ConvertFrom-Json

if ($Apply) {
    claude mcp add --transport http --scope user live $m.url --header "Authorization: Bearer $($m.token)"
} else {
    Write-Host "claude mcp add --transport http --scope user live $($m.url) --header `"Authorization: Bearer <token in $file>`""
    Write-Host "Run with -Apply to register it."
}
