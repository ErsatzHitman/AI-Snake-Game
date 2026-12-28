# Drives the real program on this desktop: drags an area on the capture screen and compares what it
# copies with the screen. Moves the pointer and replaces the clipboard.
#   scripts/e2e-windows.ps1 target\debug\Enquadre.exe [folder for pictures]
param([Parameter(Mandatory)][string]$Program, [string]$Pictures = $env:TEMP)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace Native -Name Mouse -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint flags, int x, int y, uint data, System.IntPtr extra);
'@
$env:ENQUADRE_SETTINGS_DIR = Join-Path ([IO.Path]::GetTempPath()) "enquadre-e2e-$PID"
$env:ENQUADRE_TRACE = '1'
New-Item -ItemType Directory -Force $env:ENQUADRE_SETTINGS_DIR, $Pictures | Out-Null

function Wait-Events([int]$ms) {
    $end = [DateTime]::Now.AddMilliseconds($ms)
    while ([DateTime]::Now -lt $end) { [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 10 }
}
function Save-Screen([string]$name) {
    $all = [Windows.Forms.SystemInformation]::VirtualScreen
    $image = New-Object Drawing.Bitmap $all.Width, $all.Height
    [Drawing.Graphics]::FromImage($image).CopyFromScreen($all.Location, [Drawing.Point]::Empty, $all.Size)
    $image.Save((Join-Path $Pictures $name))
    $image
}

# A window of random colors, so that a picture shifted by a pixel doesn't match.
$random = New-Object Random 7
$pattern = New-Object Drawing.Bitmap 400, 300
$draw = [Drawing.Graphics]::FromImage($pattern)
for ($y = 0; $y -lt 300; $y += 10) {
    for ($x = 0; $x -lt 400; $x += 10) {
        $color = [Drawing.Color]::FromArgb($random.Next(256), $random.Next(256), $random.Next(256))
        $draw.FillRectangle((New-Object Drawing.SolidBrush $color), $x, $y, 10, 10)
    }
}
$form = New-Object Windows.Forms.Form -Property @{
    FormBorderStyle = 'None'; StartPosition = 'Manual'; TopMost = $true; ShowInTaskbar = $false
    Location = New-Object Drawing.Point 100, 100; Size = New-Object Drawing.Size 400, 300; BackgroundImage = $pattern
}
$form.Show()
[Windows.Forms.Clipboard]::Clear()
[Native.Mouse]::SetCursorPos(60, 60) | Out-Null
Wait-Events 1000
$before = Save-Screen 'before.png'

$run = Start-Process $Program '--capture', '--copy' -PassThru -RedirectStandardError (Join-Path $Pictures 'trace.txt')
try {
    Wait-Events 5000
    Save-Screen 'capture.png' | Out-Null
    if ($run.HasExited) { throw "the capture screen closed by itself with $($run.ExitCode)" }
    [Native.Mouse]::SetCursorPos(155, 145) | Out-Null; Wait-Events 200
    [Native.Mouse]::mouse_event(2, 0, 0, 0, 0); Wait-Events 100
    foreach ($step in 1..10) { [Native.Mouse]::SetCursorPos(155 + 20 * $step, 145 + 15 * $step) | Out-Null; Wait-Events 30 }
    Save-Screen 'drag.png' | Out-Null
    [Native.Mouse]::mouse_event(4, 0, 0, 0, 0)
    for ($i = 0; $i -lt 100 -and !$run.HasExited; $i++) { Wait-Events 100 }
    if (!$run.HasExited) { throw 'the program did not end after the drag' }
    Wait-Events 300
    $copied = [Windows.Forms.Clipboard]::GetImage()
    if (!$copied) { throw 'no image on the clipboard' }
    $copied.Save((Join-Path $Pictures 'copied.png'))
    if ($copied.Width -ne 200 -or $copied.Height -ne 150) { throw "copied $($copied.Width)x$($copied.Height), not 200x150" }
    $wrong = 0
    for ($y = 0; $y -lt 150; $y++) {
        for ($x = 0; $x -lt 200; $x++) {
            $a = $copied.GetPixel($x, $y); $b = $before.GetPixel(155 + $x, 145 + $y)
            if ($a.R -ne $b.R -or $a.G -ne $b.G -or $a.B -ne $b.B) { $wrong++ }
        }
    }
    if ($wrong) { throw "$wrong pixels differ from the screen" }
    'ok    a dragged area is copied exactly, and stays on the clipboard after the program ends'
} finally {
    if (!$run.HasExited) { $run.Kill() }
    Get-Content (Join-Path $Pictures 'trace.txt') -ErrorAction SilentlyContinue
    $form.Close()
    Remove-Item -Recurse -Force $env:ENQUADRE_SETTINGS_DIR
}
