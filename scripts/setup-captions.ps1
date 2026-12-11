$ErrorActionPreference = 'Stop'
$model = 'sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8'
$sha256 = '1495E91B59D7FC53DDCA91F3431758EC99F8FA253FDB0E1E851BE0F72B14B0F9'
$speech = Join-Path $env:LOCALAPPDATA 'Live\speech'
$target = Join-Path $speech $model
$files = 'encoder.int8.onnx', 'decoder.int8.onnx', 'joiner.int8.onnx', 'tokens.txt'

function Test-SpeechModel($directory) {
    foreach ($file in $files) {
        if (!(Test-Path -LiteralPath (Join-Path $directory $file) -PathType Leaf)) { return $false }
    }
    return $true
}

if (!(Test-SpeechModel $target)) {
    New-Item -ItemType Directory -Force -Path $speech | Out-Null
    $archive = Join-Path $speech "$model.tar.bz2"
    $staging = Join-Path $speech ([Guid]::NewGuid().ToString('N'))
    try {
        if (!(Test-Path -LiteralPath $archive -PathType Leaf)) {
            curl.exe --fail --show-error --location "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/$model.tar.bz2" --output $archive
            if ($LASTEXITCODE -ne 0) { throw 'Could not download the Parakeet speech model.' }
        }
        if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -cne $sha256) {
            throw 'Parakeet model checksum mismatch.'
        }
        New-Item -ItemType Directory -Path $staging | Out-Null
        tar.exe -xf $archive -C $staging
        $package = Join-Path $staging $model
        if ($LASTEXITCODE -ne 0 -or !(Test-SpeechModel $package)) {
            throw 'Could not extract the Parakeet model.'
        }
        if (Test-Path -LiteralPath $target) {
            throw "An incomplete model exists at $target. Move it before rerunning setup."
        }
        Move-Item -LiteralPath $package -Destination $target
    } finally {
        if (Test-Path -LiteralPath $archive -PathType Leaf) { Remove-Item -LiteralPath $archive }
        if (Test-Path -LiteralPath $staging) {
            $parent = (Resolve-Path -LiteralPath $speech).Path
            $resolved = (Resolve-Path -LiteralPath $staging).Path
            if ([IO.Path]::GetDirectoryName($resolved) -eq $parent) {
                Remove-Item -LiteralPath $resolved -Recurse -Force
            }
        }
    }
}
Write-Output 'The Parakeet model for Live Captions is installed.'
