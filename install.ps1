# Install gif-to-contribution on Windows from the latest GitHub release.
#
#   irm https://raw.githubusercontent.com/RohanFredriksson/GIF-to-Contribution/master/install.ps1 | iex
#
# Environment variables:
#   G2C_VERSION      release tag to install, e.g. v2.0.0 (default: latest)
#   G2C_INSTALL_DIR  where to put the binary (default: %LOCALAPPDATA%\Programs\gif-to-contribution)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'  # makes Invoke-WebRequest much faster

$repo = 'RohanFredriksson/GIF-to-Contribution'
$bin = 'gif-to-contribution'
$version = if ($env:G2C_VERSION) { $env:G2C_VERSION } else { 'latest' }
$installDir = if ($env:G2C_INSTALL_DIR) { $env:G2C_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "Programs\$bin" }

$arch = switch ($env:PROCESSOR_ARCHITECTURE) {
    'AMD64' { 'x86_64' }
    'ARM64' { 'aarch64' }
    default { throw "Unsupported CPU '$env:PROCESSOR_ARCHITECTURE'. Build from source with: cargo install --git https://github.com/$repo" }
}
$target = "$arch-pc-windows-msvc"
$archive = "$bin-$target.zip"

# G2C_BASE_URL may be a URL or a local folder (for testing release files).
$base = if ($env:G2C_BASE_URL) { $env:G2C_BASE_URL }
        elseif ($version -eq 'latest') { "https://github.com/$repo/releases/latest/download" }
        else { "https://github.com/$repo/releases/download/$version" }

function Get-File($name, $dest) {
    if (Test-Path -LiteralPath $base -PathType Container) {
        Copy-Item -LiteralPath (Join-Path $base $name) -Destination $dest
    } else {
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$name" -OutFile $dest
    }
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    Write-Host "Downloading $archive ($version)..."
    $zip = Join-Path $tmp $archive
    Get-File $archive $zip

    try {
        Get-File "$archive.sha256" "$zip.sha256"
        $expected = ((Get-Content "$zip.sha256" -Raw).Trim() -split '\s+')[0]
        $actual = (Get-FileHash -Algorithm SHA256 $zip).Hash
        if ($expected -ne $actual) { throw "Checksum mismatch for $archive" }
    } catch [System.Net.WebException], [Microsoft.PowerShell.Commands.HttpResponseException], [System.Management.Automation.ItemNotFoundException] {
        Write-Warning 'No checksum file found; skipping verification'
    }

    Expand-Archive -Path $zip -DestinationPath $tmp -Force
    New-Item -ItemType Directory -Path $installDir -Force | Out-Null
    $exe = Join-Path $installDir "$bin.exe"
    Copy-Item -Path (Join-Path $tmp "$bin-$target\$bin.exe") -Destination $exe -Force
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

$installed = & $exe --version
Write-Host "Installed $installed to $exe"

# Add the folder to the user's PATH if it is not there yet.
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$parts = if ($userPath) { $userPath -split ';' } else { @() }
if ($parts -notcontains $installDir) {
    $newPath = (@($parts | Where-Object { $_ }) + $installDir) -join ';'
    [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
    $env:Path = "$env:Path;$installDir"
    Write-Host "Added $installDir to your PATH. Open a new terminal to use '$bin'."
}
Write-Host ''
Write-Host 'Also install ffmpeg to convert MP4 and other video files (GIF, PNG and WebP work without it):'
Write-Host '  winget install ffmpeg'
