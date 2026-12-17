# quit.ps1: quits the game without saving, whatever it shows: closes its window; in a world the game then
# asks whether to save, so it is ended instead
$game = Get-Process TS4_x64 -ErrorAction SilentlyContinue
if ($null -eq $game) { exit 0 }
[void]$game.CloseMainWindow()
if (-not $game.WaitForExit(5000)) { $game | Stop-Process -Force; Start-Sleep 5 }
