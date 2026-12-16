# shot.ps1 <name> <folder>: picture of the main screen (2560x1440), saved at 1280x720
param($n, $dir)
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;using System.Runtime.InteropServices;
public class Q2{[DllImport("user32.dll")]public static extern bool SetProcessDPIAware();}
"@
[void][Q2]::SetProcessDPIAware()
$b=New-Object Drawing.Bitmap 2560,1440;$g=[Drawing.Graphics]::FromImage($b);$g.CopyFromScreen(0,0,0,0,$b.Size)
$s=New-Object Drawing.Bitmap $b,1280,720
$s.Save("$dir/$n.png")
