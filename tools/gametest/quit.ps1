# quit.ps1: quits the game from a loaded world without saving (Esc menu clicks at 2560x1440;
# other screens: change the three points)
Add-Type @"
using System;using System.Runtime.InteropServices;
public class Q{[DllImport("user32.dll")]public static extern bool SetCursorPos(int x,int y);
[DllImport("user32.dll")]public static extern void mouse_event(uint f,int x,int y,uint d,IntPtr e);
[DllImport("user32.dll")]public static extern bool SetProcessDPIAware();}
"@
[void][Q]::SetProcessDPIAware()
function Tap($x,$y){[void][Q]::SetCursorPos($x,$y);[Q]::mouse_event(1,1,0,0,[IntPtr]::Zero);Start-Sleep -m 500;[Q]::mouse_event(2,0,0,0,[IntPtr]::Zero);Start-Sleep -m 120;[Q]::mouse_event(4,0,0,0,[IntPtr]::Zero)}
Start-Sleep 2; Tap 2539 16; Start-Sleep 3; Tap 1280 992; Start-Sleep 3; Tap 1277 776
