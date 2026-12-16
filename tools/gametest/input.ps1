# input.ps1: keys, text, clicks and drags in the game (coordinates for 2560x1440).
#   key <name>            F1..F12, esc, enter, delete, e, ...
#   combo ctrl+shift+c    keys held together
#   text "some text"      typed character by character
#   click x y | right x y | drag x1 y1 x2 y2 | move x y
param($what, $a, $b, $c, $d)
Add-Type @"
using System;using System.Runtime.InteropServices;
public class E{[DllImport("user32.dll")]public static extern void keybd_event(byte k,byte s,uint f,IntPtr e);
[DllImport("user32.dll")]public static extern bool SetCursorPos(int x,int y);
[DllImport("user32.dll")]public static extern void mouse_event(uint f,int x,int y,uint d,IntPtr e);
[DllImport("user32.dll")]public static extern short VkKeyScan(char c);
[DllImport("user32.dll")]public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")]public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")]public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")]public static extern bool ShowWindow(IntPtr h,int c);
[DllImport("user32.dll")]public static extern bool GetLastInputInfo(ref LII l);}
public struct LII{public uint s;public uint t;}
"@
[void][E]::SetProcessDPIAware()
# Every input goes to the game only: bring it to the front first, stop if that fails (else keys land elsewhere).
$game = Get-Process TS4_x64 -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if ($null -eq $game) { Write-Output "input: the game is not running"; exit 1 }
$h = $game.MainWindowHandle
if ([E]::GetForegroundWindow() -ne $h) {
  # Somebody else is using the PC (the game is not in front): touch nothing.
  $li = New-Object LII; $li.s = 8; [void][E]::GetLastInputInfo([ref]$li)
  if (([Environment]::TickCount - $li.t) -lt 60000) { Write-Output "input: somebody is using the PC, nothing sent"; exit 1 }
  [E]::keybd_event(0x12,0,0,[IntPtr]::Zero); [E]::keybd_event(0x12,0,2,[IntPtr]::Zero)   # Alt lets a background process take the focus
  [void][E]::ShowWindow($h, 9); [void][E]::SetForegroundWindow($h); Start-Sleep -m 400
  if ([E]::GetForegroundWindow() -ne $h) { Write-Output "input: the game is not in front, nothing sent"; exit 1 }
}
$named = @{ "esc"=0x1B; "enter"=0x0D; "delete"=0x2E; "back"=0x08; "ctrl"=0x11; "shift"=0x10; "alt"=0x12; "tab"=0x09;
            "space"=0x20; "left"=0x25; "up"=0x26; "right"=0x27; "down"=0x28 }
function Vk($n) { if ($named.ContainsKey($n)) { return [byte]$named[$n] }
    if ($n -match '^f(\d+)$') { return [byte](0x6F + [int]$Matches[1]) }
    return [byte]([E]::VkKeyScan($n[0]) -band 0xFF) }
function Down($k) { [E]::keybd_event($k,0,0,[IntPtr]::Zero) }
function Up($k) { [E]::keybd_event($k,0,2,[IntPtr]::Zero) }
function Tap($k) { Down $k; Start-Sleep -m 60; Up $k; Start-Sleep -m 40 }
function Mouse($f) { [E]::mouse_event($f,0,0,0,[IntPtr]::Zero) }
function Jiggle { [E]::mouse_event(1,1,0,0,[IntPtr]::Zero); Start-Sleep -m 300 }
switch ($what) {
  "key"   { Tap (Vk "$a") }
  "combo" { $ks = "$a".Split("+") | % { Vk $_ }; $ks | % { Down $_; Start-Sleep -m 40 }; Start-Sleep -m 80
            [array]::Reverse($ks); $ks | % { Up $_; Start-Sleep -m 40 } }
  "text"  { foreach ($ch in "$a".ToCharArray()) { $s = [E]::VkKeyScan($ch); $k = [byte]($s -band 0xFF)
              if ($s -band 0x100) { Down 0x10 }; Tap $k; if ($s -band 0x100) { Up 0x10 } } }
  "move"  { [void][E]::SetCursorPos($a,$b); Jiggle }
  "click" { [void][E]::SetCursorPos($a,$b); Jiggle; Mouse 2; Start-Sleep -m 120; Mouse 4 }
  "right" { [void][E]::SetCursorPos($a,$b); Jiggle; Mouse 8; Start-Sleep -m 120; Mouse 16 }
  "drag"  { $a=[int]$a; $b=[int]$b; $c=[int]$c; $d=[int]$d; [void][E]::SetCursorPos($a,$b); Jiggle; Mouse 2; Start-Sleep -m 300
            for ($i = 1; $i -le 20; $i++) { [void][E]::SetCursorPos([int]($a + ($c-$a)*$i/20), [int]($b + ($d-$b)*$i/20)); Start-Sleep -m 40 }
            Start-Sleep -m 300; Mouse 4 }
}
