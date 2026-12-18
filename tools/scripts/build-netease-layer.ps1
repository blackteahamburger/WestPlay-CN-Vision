# Build the NetEase Cloud Music layer as the installer ships it.
#
# The layer is Python, standard library only (`netease_layer/`). A player has no Python of their own,
# so the interpreter travels with it: an embeddable CPython's `python/` folder, with the layer's own
# code inside it — that is what lets `-m netease_layer` find the code with no PYTHONPATH
# (`crates/host/src/netease_layer.rs` explains and looks for exactly this shape).
#
# Reuse the embedded interpreter from a staged or installed copy of WestPlay.
#
#     pwsh -File tools/scripts/build-netease-layer.ps1
#
# A local build uses netease-layer/. The installer has a separate staging folder
# so a full development interpreter or an old copy of the service isn't bundled.
param([switch]$ForInstaller)

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$sources = Join-Path $root 'netease_layer'
$local = Join-Path $root 'netease-layer'
$output = if ($ForInstaller) { Join-Path $root 'target\installer\music' } else { $local }
$staged = Join-Path $output 'python'
$seeds = @(
    (Join-Path $local 'python'),
    $staged,
    (Join-Path $env:LOCALAPPDATA 'WestPlay\netease-layer\python'),
    (Join-Path $root 'app\qq-music-layer\python'),
    (Join-Path $root '..\WestPlay\qq-music-layer\python'),
    'D:\WestPlay\qq-music-layer\python',
    (Join-Path $env:LOCALAPPDATA 'WestPlay\qq-music-layer\python')
)
if (-not (Test-Path $sources)) {
    throw "The layer's sources are missing: $sources"
}
$seed = $seeds | Where-Object { Test-Path (Join-Path $_ 'python.exe') } | Select-Object -First 1
if (-not $seed) {
    throw ("No interpreter to seed from (looked in: " + ($seeds -join '; ') + ")")
}

Write-Host "WestPlay's NetEase Cloud Music layer" -ForegroundColor Cyan
Write-Host "  sources  $sources"
Write-Host "  output   $output"

New-Item -ItemType Directory -Path (Join-Path $staged 'netease_layer') -Force | Out-Null

# The interpreter: the pieces this layer imports, and nothing else.
#   socket/ssl      -> _socket, _ssl, libssl, libcrypto
#   hashlib         -> _hashlib
#   http.server     -> in python312.zip
#   unicodedata     -> unicodedata.pyd
# Everything else is third-party size (`_decimal`, `_sqlite3`, `Lib/`, ...) a layer with no
# dependencies has no use for.
$files = @(
    'python.exe', 'pythonw.exe', 'python3.dll', 'python312.dll', 'python312.zip', 'python312._pth',
    'vcruntime140.dll', 'vcruntime140_1.dll', 'libffi-8.dll', 'libssl-3.dll', 'libcrypto-3.dll',
    '_socket.pyd', '_ssl.pyd', '_hashlib.pyd', 'unicodedata.pyd', 'select.pyd',
    'LICENSE.txt'
)
foreach ($name in $files) {
    $from = Join-Path $seed $name
    if (-not (Test-Path $from)) { throw "Missing from the seed interpreter: $name" }
    if ($seed -ne $staged) { Copy-Item -LiteralPath $from -Destination (Join-Path $staged $name) }
}

# The layer's code, inside the runtime's folder (see above).
$modules = Join-Path $staged 'netease_layer'
Copy-Item (Join-Path $sources '*.py') $modules -Force

# Keep a previous code-only installation in sync when the build directory is reused.
$legacy = Join-Path $output 'netease_layer'
if (Test-Path -LiteralPath $legacy -PathType Container) {
    Copy-Item (Join-Path $sources '*.py') $legacy -Force
}

# Use the same working directory and interpreter as WestPlay.
Push-Location -LiteralPath $output
try {
    & (Join-Path $staged 'python.exe') -B (Join-Path $sources 'tests\test_layer.py') BundledServiceTests
    if ($LASTEXITCODE -ne 0) { throw "Music service checks failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}

$size = (Get-ChildItem $output -Recurse -File | Measure-Object -Property Length -Sum).Sum
Write-Host ("  done: {0:N1} MB" -f ($size / 1MB)) -ForegroundColor Green
