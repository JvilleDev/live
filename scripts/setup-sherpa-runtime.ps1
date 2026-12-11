$ErrorActionPreference = 'Stop'
$package = 'sherpa-onnx-v2.0.4-win-x64-static-MD-Release-lib'
$sha256 = 'C9AFB449C896C823FE29FB46D1A7E05FB064258547B3496AD227FAD9F8DDAF07'
$cache = Join-Path (Split-Path $PSScriptRoot) 'target\sherpa-runtime'
$destination = Join-Path $cache $package
$lib = Join-Path $destination 'lib'

function Test-Runtime($directory) {
    (Test-Path -LiteralPath (Join-Path $directory 'sherpa-onnx-c-api.lib') -PathType Leaf) -and
        (Test-Path -LiteralPath (Join-Path $directory 'onnxruntime.lib') -PathType Leaf)
}

if (!(Test-Runtime $lib)) {
    New-Item -ItemType Directory -Force -Path $cache | Out-Null
    $staging = Join-Path $cache ([Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $staging | Out-Null
    try {
        $archive = Join-Path $staging "$package.tar.bz2"
        Write-Host "Downloading $package"
        curl.exe --fail --silent --show-error --location --max-time 600 "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/$package.tar.bz2" --output $archive
        if ($LASTEXITCODE -ne 0) { throw 'Could not download the Sherpa ONNX /MD package.' }
        if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -cne $sha256) {
            throw 'The Sherpa ONNX /MD package checksum did not match.'
        }
        Write-Host "Extracting $package"
        # The tar of the GitHub Windows runners hangs on bzip2; 7-Zip, which they carry, does not.
        $sevenZip = (Get-Command 7z.exe -ErrorAction SilentlyContinue).Source
        if ($sevenZip) {
            & $sevenZip x $archive "-o$staging" -y -bso0 -bsp0
            if ($LASTEXITCODE -eq 0) { & $sevenZip x (Join-Path $staging "$package.tar") "-o$staging" -y -bso0 -bsp0 }
        } else {
            tar.exe -xf $archive -C $staging
        }
        $extracted = Join-Path $staging $package
        if ($LASTEXITCODE -ne 0 -or !(Test-Runtime (Join-Path $extracted 'lib'))) {
            throw 'The Sherpa ONNX /MD archive is missing its libraries.'
        }
        if (!(Test-Runtime $lib)) {
            [IO.Directory]::Move($extracted, $destination)
        }
    } finally {
        $resolved = (Resolve-Path -LiteralPath $staging).Path
        if ([IO.Path]::GetDirectoryName($resolved) -eq (Resolve-Path -LiteralPath $cache).Path) {
            Remove-Item -LiteralPath $resolved -Recurse -Force
        }
    }
}
Write-Output $lib
