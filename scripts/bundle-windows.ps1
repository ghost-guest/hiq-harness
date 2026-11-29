# Build the HIQ Windows x64 portable directory, installer and zip.
#
# The GUI is Orbit's GPUI shell. The agent runtime is Dima's App Server. The
# sidecar versions are pinned to the same releases HIQ ships on macOS; the
# Windows package is assembled, not reimplemented, by this script.

param(
    [string]$DimaVersion = $(if ($env:DIMA_VERSION) { $env:DIMA_VERSION } else { "0.1.0-alpha.30" }),
    [string]$XerjVersion = $(if ($env:XERJ_VERSION) { $env:XERJ_VERSION } else { "v1.0.0-rc.105" }),
    [string]$RtkVersion = $(if ($env:RTK_VERSION) { $env:RTK_VERSION } else { "v1.2.1" }),
    [string]$AgentDesktopVersion = $(if ($env:AGENT_DESKTOP_VERSION) { $env:AGENT_DESKTOP_VERSION } else { "v1.3.1" }),
    [string]$BeaconVersion = $(if ($env:BEACON_VERSION) { $env:BEACON_VERSION } else { "1.3.68" })
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path "apps/orbit/crates/orbit-pi/Cargo.toml" -Pattern '^version = "(.+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
$triple = "x86_64-pc-windows-msvc"
Write-Host "HIQ $version ($triple)"

cargo build --locked --release --target $triple `
    -p orbit-dim-bridge `
    -p hiq-memory-mcp `
    -p hiq-tools-mcp `
    -p hiq-gateway `
    -p hiq-relay `
    -p hiq-proxy `
    -p hiq-external-runner `
    -p hiq-xerj `
    -p hiq-desktop-launcher
if ($LASTEXITCODE -ne 0) { throw "HIQ Rust sidecars failed" }

Push-Location "apps/orbit"
try {
    cargo build --locked --release --target $triple -p orbit-pi
    if ($LASTEXITCODE -ne 0) { throw "HIQ desktop failed" }
} finally {
    Pop-Location
}

$go = Get-Command go -ErrorAction SilentlyContinue
if (-not $go) { throw "找不到 Go；agent-beacon 的 HIQ 启动器需要 Go 1.24+" }
Push-Location "plugins/hiq-beacon"
try {
    New-Item -ItemType Directory -Force bin | Out-Null
    go build -trimpath -o bin/hiq-beacon.exe .
    if ($LASTEXITCODE -ne 0) { throw "hiq-beacon 启动器构建失败" }
} finally {
    Pop-Location
}

$deps = Join-Path $root "target/windows-deps"
$downloads = Join-Path $deps "downloads"
$extract = Join-Path $deps "extract"
New-Item -ItemType Directory -Force $downloads | Out-Null
New-Item -ItemType Directory -Force $extract | Out-Null

function Download([string]$url, [string]$destination) {
    if (-not (Test-Path $destination)) {
        Write-Host "下载 $url"
        Invoke-WebRequest -Uri $url -OutFile $destination -UseBasicParsing
    }
}

function Assert-Sha256([string]$path, [string]$expected) {
    $actual = (Get-FileHash -Algorithm SHA256 -Path $path).Hash.ToLowerInvariant()
    $expected = $expected.Trim().ToLowerInvariant()
    if ($actual -ne $expected) {
        throw "SHA256 不匹配：$path expected=$expected actual=$actual"
    }
}

function Find-Binary([string]$root, [string]$name) {
    $found = Get-ChildItem -Path $root -Recurse -File -Filter $name | Select-Object -First 1
    if (-not $found) { throw "压缩包里没有 $name：$root" }
    return $found.FullName
}

$dimPack = Join-Path $downloads "dimcode-windows-x64.tgz"
if (-not (Test-Path $dimPack)) {
    $packed = (npm pack "dimcode-windows-x64@$DimaVersion" --pack-destination $downloads --silent).Trim()
    if ($LASTEXITCODE -ne 0) { throw "npm pack dimcode-windows-x64 失败" }
    Move-Item -Force (Join-Path $downloads $packed) $dimPack
}
$dimDir = Join-Path $extract "dimcode"
New-Item -ItemType Directory -Force $dimDir | Out-Null
tar -xzf $dimPack -C $dimDir
if ($LASTEXITCODE -ne 0) { throw "解包 Dima 失败" }
$dimBin = Find-Binary $dimDir "dimcode.exe"

$xerjAsset = "xerj-$($XerjVersion.TrimStart('v'))-x86_64-pc-windows-msvc.zip"
$xerjUrl = "https://github.com/xerj-org/xerj/releases/download/$XerjVersion/$xerjAsset"
$xerjZip = Join-Path $downloads $xerjAsset
$xerjSha = Join-Path $downloads "$xerjAsset.sha256"
Download $xerjUrl $xerjZip
Download "$xerjUrl.sha256" $xerjSha
$xerjExpected = (Get-Content $xerjSha -Raw).Split()[0]
Assert-Sha256 $xerjZip $xerjExpected
$xerjDir = Join-Path $extract "xerj"
New-Item -ItemType Directory -Force $xerjDir | Out-Null
Expand-Archive -Path $xerjZip -DestinationPath $xerjDir -Force
$xerjBin = Find-Binary $xerjDir "xerj.exe"

$rtkAsset = "rtk-oss-x86_64-pc-windows-msvc.zip"
$rtkUrl = "https://github.com/rtk-ai/rtk/releases/download/$RtkVersion/$rtkAsset"
$rtkZip = Join-Path $downloads $rtkAsset
$rtkSums = Join-Path $downloads "rtk-checksums.txt"
Download $rtkUrl $rtkZip
Download "https://github.com/rtk-ai/rtk/releases/download/$RtkVersion/checksums.txt" $rtkSums
$rtkExpected = (Get-Content $rtkSums | Where-Object { $_ -match ([regex]::Escape($rtkAsset) + '$') } |
    ForEach-Object { ($_ -split '\s+')[0] } | Select-Object -First 1)
if (-not $rtkExpected) { throw "checksums.txt 里没有 $rtkAsset" }
Assert-Sha256 $rtkZip $rtkExpected
$rtkDir = Join-Path $extract "rtk"
New-Item -ItemType Directory -Force $rtkDir | Out-Null
Expand-Archive -Path $rtkZip -DestinationPath $rtkDir -Force
$rtkBin = Find-Binary $rtkDir "rtk.exe"

$agentAsset = "agent-desktop-$AgentDesktopVersion-x86_64-pc-windows-msvc.tar.gz"
$agentUrl = "https://github.com/vercel-labs/agent-desktop/releases/download/$AgentDesktopVersion/$agentAsset"
$agentTar = Join-Path $downloads $agentAsset
$agentSums = Join-Path $downloads "agent-desktop-checksums.txt"
Download $agentUrl $agentTar
Download "https://github.com/vercel-labs/agent-desktop/releases/download/$AgentDesktopVersion/checksums.txt" $agentSums
$agentExpected = (Get-Content $agentSums | Where-Object { $_ -match ([regex]::Escape($agentAsset) + '$') } |
    ForEach-Object { ($_ -split '\s+')[0] } | Select-Object -First 1)
if (-not $agentExpected) { throw "checksums.txt 里没有 $agentAsset" }
Assert-Sha256 $agentTar $agentExpected
$agentDir = Join-Path $extract "agent-desktop"
New-Item -ItemType Directory -Force $agentDir | Out-Null
tar -xzf $agentTar -C $agentDir
if ($LASTEXITCODE -ne 0) { throw "解包 agent-desktop 失败" }
$agentBin = Find-Binary $agentDir "agent-desktop.exe"

$beaconTag = "v$($BeaconVersion.TrimStart('v'))"
$beaconAsset = "beacon_$($BeaconVersion.TrimStart('v'))_windows_amd64.zip"
$beaconUrl = "https://github.com/Asymptote-Labs/agent-beacon/releases/download/$beaconTag/$beaconAsset"
$beaconZip = Join-Path $downloads $beaconAsset
$beaconSums = Join-Path $downloads "beacon-checksums.txt"
Download $beaconUrl $beaconZip
Download "https://github.com/Asymptote-Labs/agent-beacon/releases/download/$beaconTag/checksums.txt" $beaconSums
$beaconExpected = (Get-Content $beaconSums | Where-Object { $_ -match ([regex]::Escape($beaconAsset) + '$') } |
    ForEach-Object { ($_ -split '\s+')[0] } | Select-Object -First 1)
if (-not $beaconExpected) { throw "checksums.txt 里没有 $beaconAsset" }
Assert-Sha256 $beaconZip $beaconExpected
$beaconDir = Join-Path $extract "beacon"
New-Item -ItemType Directory -Force $beaconDir | Out-Null
Expand-Archive -Path $beaconZip -DestinationPath $beaconDir -Force
$beaconBin = Find-Binary $beaconDir "beacon.exe"
$beaconHooksBin = Find-Binary $beaconDir "beacon-hooks.exe"

$package = "HIQ-$version-$triple"
$stage = Join-Path $root "dist/$package"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force (Join-Path $stage "bin") | Out-Null
New-Item -ItemType Directory -Force (Join-Path $stage "resources") | Out-Null
New-Item -ItemType Directory -Force (Join-Path $stage "licenses") | Out-Null

$rootRelease = Join-Path $root "target/$triple/release"
$orbitRelease = Join-Path $root "apps/orbit/target/$triple/release"
Copy-Item (Join-Path $rootRelease "HIQ.exe") (Join-Path $stage "HIQ.exe")
Copy-Item (Join-Path $orbitRelease "orbit-pi.exe") (Join-Path $stage "bin/HIQApp.exe")
Copy-Item (Join-Path $rootRelease "orbit-dim-bridge.exe") (Join-Path $stage "bin/dima-bridge.exe")
foreach ($name in @(
    "hiq-memory-mcp",
    "hiq-tools-mcp",
    "hiq-gateway",
    "hiq-relay",
    "hiq-proxy",
    "hiq-external-runner",
    "hiq-xerj"
)) {
    Copy-Item (Join-Path $rootRelease "$name.exe") (Join-Path $stage "bin/$name.exe")
}
Copy-Item $dimBin (Join-Path $stage "bin/dimcode.exe")
Copy-Item $xerjBin (Join-Path $stage "bin/xerj.exe")
Copy-Item $rtkBin (Join-Path $stage "bin/rtk.exe")
Copy-Item $agentBin (Join-Path $stage "bin/agent-desktop.exe")
Copy-Item "plugins/hiq-beacon/bin/hiq-beacon.exe" (Join-Path $stage "bin/hiq-beacon.exe")
Copy-Item $beaconBin (Join-Path $stage "bin/beacon.exe")
Copy-Item $beaconHooksBin (Join-Path $stage "bin/beacon-hooks.exe")
Copy-Item "resources/dima-models.json" (Join-Path $stage "resources/dima-models.json")
Copy-Item "apps/orbit/assets/icons/icon.ico" (Join-Path $stage "icon.ico")
Copy-Item "apps/orbit/LICENSE" (Join-Path $stage "licenses/HIQ-LICENSE")
Copy-Item "apps/orbit/NOTICE" (Join-Path $stage "licenses/HIQ-NOTICE")
Copy-Item "vendor/licenses/*-LICENSE" (Join-Path $stage "licenses/")
Copy-Item "vendor/licenses/*-NOTICE" (Join-Path $stage "licenses/")
Copy-Item "apps/orbit/bundled-skills/LICENSE" (Join-Path $stage "licenses/100X-LICENSE")
Copy-Item "apps/orbit/bundled-skills/NOTICE.md" (Join-Path $stage "licenses/100X-NOTICE.md")

$iscc = $env:ISCC
if (-not $iscc) {
    $iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
}
if (-not $iscc) {
    foreach ($candidate in @(
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    )) {
        if ($candidate -and (Test-Path $candidate)) { $iscc = $candidate; break }
    }
}
if (-not $iscc) { throw "找不到 Inno Setup 6 的 ISCC.exe" }

$dist = Join-Path $root "dist"
& $iscc `
    "/DAppVersion=$version" `
    "/DSourceDir=$stage" `
    "/DOutputDir=$dist" `
    "scripts/installer/hiq.iss"
if ($LASTEXITCODE -ne 0) { throw "Inno Setup 编译失败" }

$zip = Join-Path $root "dist/$package.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -CompressionLevel Optimal

$setup = Join-Path $root "dist/HIQ-$version-x86_64-Setup.exe"
if (-not (Test-Path $setup)) { throw "安装包没有生成：$setup" }
Write-Host "Created $setup"
Write-Host "Created $zip"
