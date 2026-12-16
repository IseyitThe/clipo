# Dev helper: exercise the area selector and save what it produced.
# Usage: .\scripts\dev-overlay.ps1 [-X0 300 -Y0 220 -X1 900 -Y1 640] [-KeepOpen]

param(
    [int]$X0 = 300,
    [int]$Y0 = 220,
    [int]$X1 = 900,
    [int]$Y1 = 640,
    [switch]$KeepOpen
)

Add-Type -TypeDefinition @"
using System; using System.Text; using System.Runtime.InteropServices;
public class ClipoDev2 {
 [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
 [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
 public delegate bool EnumProc(IntPtr h, IntPtr l);
 [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
}
"@
[void][ClipoDev2]::SetProcessDpiAwarenessContext([IntPtr]-4)

function Get-Windows([int]$procId, [string]$className) {
    $script:acc = New-Object System.Collections.ArrayList
    $cb = [ClipoDev2+EnumProc]{
        param($h, $l)
        $o = 0
        [void][ClipoDev2]::GetWindowThreadProcessId($h, [ref]$o)
        if ($o -eq $procId) {
            $sb = New-Object System.Text.StringBuilder 256
            [void][ClipoDev2]::GetClassNameW($h, $sb, 256)
            if ($sb.ToString() -eq $className) { [void]$script:acc.Add($h) }
        }
        return $true
    }
    [void][ClipoDev2]::EnumWindows($cb, [IntPtr]::Zero)
    return $script:acc
}

function Mouse-LParam([int]$x, [int]$y) { return [IntPtr]((($y -band 0xFFFF) -shl 16) -bor ($x -band 0xFFFF)) }

function Save-Screen([string]$path) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $bmp.Save($path)
    $g.Dispose(); $bmp.Dispose()
}

$tmp = Join-Path $env:TEMP "clipo-dev"
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root "target\release\clipo.exe"
$err = "$tmp\overlay-err.txt"

Get-Process clipo -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300
$before = @(Get-ChildItem (Join-Path $env:USERPROFILE "Pictures\clipo") -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Name)

$p = Start-Process -FilePath $exe -RedirectStandardError $err -PassThru
Start-Sleep -Milliseconds 1200

$ctrl = [IntPtr]((Get-Windows $p.Id "clipo.controller") | Select-Object -First 1)
[void][ClipoDev2]::PostMessageW($ctrl, 0x0312, [IntPtr]1, [IntPtr]0)
Start-Sleep -Milliseconds 900

$overlays = @(Get-Windows $p.Id "clipo.overlay")
Write-Host "overlays=$($overlays.Count)"
if ($overlays.Count -eq 0) { Get-Content $err; exit 1 }
$h = [IntPtr]$overlays[0]

Save-Screen "$tmp\overlay-idle.png"
[void][ClipoDev2]::PostMessageW($h, 0x0200, [IntPtr]0, (Mouse-LParam $X0 $Y0))
[void][ClipoDev2]::PostMessageW($h, 0x0201, [IntPtr]1, (Mouse-LParam $X0 $Y0))
Start-Sleep -Milliseconds 200
[void][ClipoDev2]::PostMessageW($h, 0x0200, [IntPtr]1, (Mouse-LParam $X1 $Y1))
Start-Sleep -Milliseconds 400
Save-Screen "$tmp\overlay-drag.png"
[void][ClipoDev2]::PostMessageW($h, 0x0202, [IntPtr]0, (Mouse-LParam $X1 $Y1))
Start-Sleep -Milliseconds 1500

Write-Host "--- stderr ---"
Get-Content $err -ErrorAction SilentlyContinue | Select-Object -Last 8

$new = @(Get-ChildItem (Join-Path $env:USERPROFILE "Pictures\clipo") -ErrorAction SilentlyContinue |
    Where-Object { $before -notcontains $_.Name } | Sort-Object LastWriteTime -Descending)
Write-Host "--- new files ---"
$new | Select-Object Name, Length | Format-Table -AutoSize
if ($new.Count -gt 0) {
    Copy-Item $new[0].FullName "$tmp\crop-latest.png" -Force
    Add-Type -AssemblyName System.Windows.Forms
    $img = [System.Windows.Forms.Clipboard]::GetImage()
    if ($img) { Write-Host "clipboard: $($img.Width)x$($img.Height)"; $img.Dispose() }
}

if (-not $KeepOpen) { Get-Process clipo -ErrorAction SilentlyContinue | Stop-Process -Force }
