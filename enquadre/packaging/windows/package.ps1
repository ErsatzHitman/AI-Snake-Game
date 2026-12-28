# Makes enquadre-<version>-windows-<arch>-portable.zip and -Setup.exe in dist\windows, after
#   cargo build -p enquadre --profile dist --target <x86_64|aarch64>-pc-windows-msvc
# The installer needs NSIS 3 (makensis on PATH).
#   packaging\windows\package.ps1 -Version <x.y.z> -Arch <x64|arm64>
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][ValidateSet("x64", "arm64")][string]$Arch
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$target = @{ x64 = "x86_64"; arm64 = "aarch64" }[$Arch] + "-pc-windows-msvc"
$built = "$root\target\$target\dist"
$out = "$root\dist\windows"
$name = "$out\enquadre-$Version-windows-$Arch"

# Both programs need the Visual C++ runtime, which not every PC has.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$studio = & $vswhere -latest -products * -property installationPath
$runtime = Get-Item "$studio\VC\Redist\MSVC\*\$Arch\Microsoft.VC*.CRT\vcruntime140.dll" | Sort-Object FullName | Select-Object -Last 1
if (!$runtime) { throw "The Visual Studio Build Tools have no vcruntime140.dll for $Arch" }

# The core is a library beside the executable. Neither runs without the other.
$stage = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
New-Item -ItemType Directory $out, $stage -Force | Out-Null
try {
    Copy-Item "$built\Enquadre.exe", "$built\enquadre_core.dll", $runtime.FullName $stage
    Copy-Item "$root\LICENSE" "$stage\LICENSE.txt"
    Compress-Archive "$stage\*" "$name-portable.zip" -Force

    $defines = "-DVERSION=$Version", "-DARCH=$Arch", "-DEXE=$stage\Enquadre.exe", "-DCORE=$stage\enquadre_core.dll", "-DRUNTIME=$stage\vcruntime140.dll",
        "-DLICENSE=$stage\LICENSE.txt", "-DICON=$root\assets\logo\enquadre.ico", "-DOUTPUT=$name-Setup.exe"
    if ($env:ENQUADRE_WEBSITE_URL) { $defines += "-DWEBSITE=$env:ENQUADRE_WEBSITE_URL" }
    makensis -V3 @defines "$PSScriptRoot\installer.nsi"
    if ($LASTEXITCODE -ne 0) { throw "makensis failed" }
} finally {
    Remove-Item $stage -Recurse -Force
}
Get-Item "$name-*"
