# key.ps1 <esc|1|2|3|click> [x y]: Esc, a speed key, or a left click at x,y (2560x1440) in the game
param($what, $x, $y)
Add-Type @"
using System;using System.Runtime.InteropServices;
public class K{[DllImport("user32.dll")]public static extern void keybd_event(byte k,byte s,uint f,IntPtr e);
[DllImport("user32.dll")]public static extern bool SetCursorPos(int x,int y);
[DllImport("user32.dll")]public static extern void mouse_event(uint f,int x,int y,uint d,IntPtr e);
[DllImport("user32.dll")]public static extern bool SetProcessDPIAware();}
"@
[void][K]::SetProcessDPIAware()
$keys = @{ "esc" = 0x1B; "1" = 0x31; "2" = 0x32; "3" = 0x33 }
if ($keys.ContainsKey("$what")) { $k = [byte]$keys["$what"]; [K]::keybd_event($k,0,0,[IntPtr]::Zero); Start-Sleep -m 80; [K]::keybd_event($k,0,2,[IntPtr]::Zero) }
else { [void][K]::SetCursorPos($x,$y); [K]::mouse_event(1,1,0,0,[IntPtr]::Zero); Start-Sleep -m 400; [K]::mouse_event(2,0,0,0,[IntPtr]::Zero); Start-Sleep -m 120; [K]::mouse_event(4,0,0,0,[IntPtr]::Zero) }
