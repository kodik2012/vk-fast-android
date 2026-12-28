# Builds an ARM64 (arm64-v8a) debug-signed APK for VK Fast without Gradle:
#   cargo build libmain.so -> aapt2 (resources + manifest + R.java) ->
#   javac + d8 (Java media service -> classes.dex) -> add
#   lib/arm64-v8a/libmain.so and classes.dex -> zipalign -> apksigner.
#
# Requirements: Rust with the aarch64-linux-android target, Android NDK r26+,
# Android build-tools (aapt2, d8, zipalign, apksigner), platform android.jar
# (API 34+), and a JDK 17 (javac).
# On Windows without Visual Studio build tools use the GNU host toolchain:
#   rustup toolchain install 1.98.0-x86_64-pc-windows-gnu --profile minimal
#   rustup target add aarch64-linux-android --toolchain 1.98.0-x86_64-pc-windows-gnu
#   pwsh -File android/build-apk.ps1 -Toolchain 1.98.0-x86_64-pc-windows-gnu
#
# Usage:
#   pwsh -File android/build-apk.ps1
#   pwsh -File android/build-apk.ps1 -Ndk C:\Android\Sdk\ndk\27.2.12479018 -Output .\vk-fast.apk
param(
    [string]$Ndk = $env:ANDROID_NDK_HOME,
    [string]$BuildTools = "",
    [string]$AndroidJar = "",
    [string]$Keystore = "",
    [string]$Output = "",
    [int]$MinApi = 26,
    [int]$TargetApi = 34,
    [string]$ProfileName = "release",
    [string]$Toolchain = "",
    [string]$TargetDir = "",
    [switch]$SkipCargo
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# The GNU host toolchain's dlltool cannot handle non-ASCII paths in the
# build-script output directory; keep target/ in an ASCII temp folder then.
if (-not $TargetDir) {
    if ($root -match '[^\x00-\x7F]') {
        $TargetDir = Join-Path $env:TEMP "vkfast-target"
    } else {
        $TargetDir = Join-Path $root "target"
    }
}
$TargetDir = [System.IO.Path]::GetFullPath($TargetDir)
$env:CARGO_TARGET_DIR = $TargetDir

function Find-First {
    param([string[]]$Candidates, [string]$What)
    foreach ($c in $Candidates) {
        if ($c -and (Test-Path $c)) { return (Resolve-Path $c).Path }
    }
    throw "$What not found. Pass it explicitly (see -Ndk/-BuildTools/-AndroidJar/-Keystore)."
}

if (-not $Ndk) {
    $Ndk = Find-First -What "Android NDK" -Candidates (@(
        (Get-ChildItem "$env:LOCALAPPDATA\Android\Sdk\ndk" -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending | ForEach-Object { $_.FullName })
        (Get-ChildItem "$env:USERPROFILE\android-toolchain" -Directory -Filter "android-ndk-*" -ErrorAction SilentlyContinue | Sort-Object Name -Descending | ForEach-Object { $_.FullName })
        (Get-ChildItem "C:\" -Directory -Filter "android-ndk-*" -ErrorAction SilentlyContinue | Sort-Object Name -Descending | ForEach-Object { $_.FullName })
    ))
}
if (-not $BuildTools) {
    $BuildTools = Find-First -What "Android build-tools" -Candidates (@(
        "C:\nd\bt\android-14",
        (Get-ChildItem "$env:LOCALAPPDATA\Android\Sdk\build-tools" -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending | ForEach-Object { $_.FullName })
    ))
}
if (-not $AndroidJar) {
    $AndroidJar = Find-First -What "android.jar (platform API $TargetApi)" -Candidates (@(
        "C:\nd\plat\android-$TargetApi\android.jar",
        "$env:LOCALAPPDATA\Android\Sdk\platforms\android-$TargetApi\android.jar",
        (Get-ChildItem "C:\nd\plat" -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending | ForEach-Object { Join-Path $_.FullName "android.jar" })
    ))
}
if (-not $Keystore) {
    $Keystore = Find-First -What "debug keystore" -Candidates @(
        "C:\nd\debug.keystore",
        "$env:USERPROFILE\.android\debug.keystore"
    )
}
$Keystore = (Resolve-Path $Keystore).Path
$keystorePass = "android"
$keystoreAlias = "androiddebugkey"

$hostTag = "windows-x86_64"
$llvmBin = Join-Path $Ndk "toolchains\llvm\prebuilt\$hostTag\bin"
if (-not (Test-Path $llvmBin)) { throw "NDK LLVM bin not found: $llvmBin" }
$clang = Join-Path $llvmBin "aarch64-linux-android$MinApi-clang.cmd"
if (-not (Test-Path $clang)) { throw "NDK compiler not found: $clang" }

# JDK is needed early: javac compiles the Java media service and d8 turns it
# into classes.dex (apksigner later uses the same JAVA_HOME/java on PATH).
if (-not $env:JAVA_HOME -or -not (Test-Path (Join-Path $env:JAVA_HOME "bin\java.exe"))) {
    $jdk = Get-ChildItem "C:\nd\jdk" -Directory -Filter "jdk-*" -ErrorAction SilentlyContinue |
        Sort-Object Name -Descending | Select-Object -First 1
    if (-not $jdk) {
        $jdk = Get-ChildItem "$env:ProgramFiles\Java" -Directory -ErrorAction SilentlyContinue |
            Sort-Object Name -Descending | Select-Object -First 1
    }
    if ($jdk) {
        $env:JAVA_HOME = $jdk.FullName
        $env:PATH = "$(Join-Path $jdk.FullName 'bin');$env:PATH"
    }
}
$javac = if ($env:JAVA_HOME) { Join-Path $env:JAVA_HOME "bin\javac.exe" } else { "" }
if (-not $javac -or -not (Test-Path $javac)) {
    throw "javac not found. Install JDK 17 and set JAVA_HOME."
}

# ---- 1. Rust shared library ------------------------------------------------
if (-not $SkipCargo) {
    $env:ANDROID_NDK_HOME = (Resolve-Path $Ndk).Path
    $env:CC_aarch64_linux_android = $clang
    $env:CXX_aarch64_linux_android = Join-Path $llvmBin "aarch64-linux-android$MinApi-clang++.cmd"
    $env:AR_aarch64_linux_android = Join-Path $llvmBin "llvm-ar.exe"
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $clang

    $cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
    if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe" }
    # A GNU host toolchain keeps its linker tools (dlltool/ld) in self-contained;
    # dlltool.exe also needs as.exe (with libintl/libiconv/zlib/zstd DLLs) next
    # to it, see docs/android.md.
    if ($Toolchain) {
        $gnuSelfContained = Join-Path $env:USERPROFILE ".rustup\toolchains\$Toolchain\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained"
        if ($Toolchain -like "*windows-gnu") {
            if (-not (Test-Path (Join-Path $gnuSelfContained "as.exe"))) {
                throw "GNU host toolchain has no as.exe in $gnuSelfContained; see docs/android.md"
            }
            $env:PATH = "$gnuSelfContained;$env:PATH"
        }
        $cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
    }
    $cargoArgs = @()
    if ($Toolchain) { $cargoArgs += "+$Toolchain" }
    $cargoArgs += @("build", "-p", "vk-fast-android", "--lib", "--profile", $ProfileName, "--target", "aarch64-linux-android", "--locked")
    & $cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

$profileDir = $ProfileName
$so = Join-Path $TargetDir "aarch64-linux-android\$profileDir\libmain.so"
if (-not (Test-Path $so)) { throw "libmain.so not found: $so" }

# ---- 2. Resources + manifest ----------------------------------------------
$build = Join-Path $TargetDir "android-apk"
Remove-Item $build -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $build | Out-Null

$version = "0.15.0"
$verLine = Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version\s*=\s*"(\d+)\.(\d+)\.(\d+)"' | Select-Object -First 1
if ($verLine) {
    $version = $verLine.Matches[0].Groups[1].Value + "." + $verLine.Matches[0].Groups[2].Value + "." + $verLine.Matches[0].Groups[3].Value
    $versionCode = [int]$verLine.Matches[0].Groups[1].Value * 10000 + [int]$verLine.Matches[0].Groups[2].Value * 100 + [int]$verLine.Matches[0].Groups[3].Value
} else {
    $versionCode = 1
}

# aapt2 cannot open directories or files under non-ASCII paths (e.g. a
# Cyrillic user profile), so stage resources and the manifest in $build.
$resDir = Join-Path $build "res"
Copy-Item (Join-Path $PSScriptRoot "res") $resDir -Recurse -Force
$manifest = Join-Path $build "AndroidManifest.xml"
Copy-Item (Join-Path $PSScriptRoot "AndroidManifest.xml") $manifest -Force

$aapt2 = Join-Path $BuildTools "aapt2.exe"
& $aapt2 compile --dir $resDir -o (Join-Path $build "res.zip")
if ($LASTEXITCODE -ne 0) { throw "aapt2 compile failed" }

$genDir = Join-Path $build "gen"
New-Item -ItemType Directory -Force -Path $genDir | Out-Null

$baseApk = Join-Path $build "base.apk"
& $aapt2 link `
    -o $baseApk `
    -I $AndroidJar `
    --manifest $manifest `
    --java $genDir `
    --min-sdk-version $MinApi `
    --target-sdk-version $TargetApi `
    --version-code $versionCode `
    --version-name $version `
    (Join-Path $build "res.zip")
if ($LASTEXITCODE -ne 0) { throw "aapt2 link failed" }

# ---- 2b. Java media service -> classes.dex ---------------------------------
$javaSrc = Join-Path $build "java-src"
Copy-Item (Join-Path $PSScriptRoot "java") $javaSrc -Recurse -Force
$sources = @(Get-ChildItem $javaSrc -Recurse -Filter "*.java" | ForEach-Object { $_.FullName })
$sources += @(Get-ChildItem $genDir -Recurse -Filter "*.java" | ForEach-Object { $_.FullName })
if ($sources.Count -eq 0) { throw "No Java sources found for the media service" }

$classes = Join-Path $build "classes"
New-Item -ItemType Directory -Force -Path $classes | Out-Null
& $javac -encoding UTF-8 -source 8 -target 8 -Xlint:-options `
    -bootclasspath $AndroidJar -classpath $AndroidJar -d $classes @sources
if ($LASTEXITCODE -ne 0) { throw "javac failed" }

$d8 = Join-Path $BuildTools "d8.bat"
if (-not (Test-Path $d8)) { $d8 = Join-Path $BuildTools "d8" }
if (-not (Test-Path $d8)) { throw "d8 not found in build-tools: $BuildTools" }
$dexDir = Join-Path $build "dex"
New-Item -ItemType Directory -Force -Path $dexDir | Out-Null
$classFiles = @(Get-ChildItem $classes -Recurse -Filter "*.class" | ForEach-Object { $_.FullName })
& $d8 --release --min-api $MinApi --lib $AndroidJar --output $dexDir @classFiles
if ($LASTEXITCODE -ne 0) { throw "d8 failed" }
$dex = Join-Path $dexDir "classes.dex"
if (-not (Test-Path $dex)) { throw "classes.dex was not produced: $dex" }

# ---- 3. Strip + put lib/arm64-v8a/libmain.so and classes.dex into the APK --
$stripped = Join-Path $build "libmain.so"
Copy-Item $so $stripped -Force
$strip = Join-Path $llvmBin "llvm-strip.exe"
if (Test-Path $strip) { & $strip --strip-unneeded $stripped }

Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::Open($baseApk, 'Update')
$entryName = "lib/arm64-v8a/libmain.so"
$old = $zip.GetEntry($entryName)
if ($old) { $old.Delete() }
$entry = [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
    $zip, $stripped, $entryName, [System.IO.Compression.CompressionLevel]::NoCompression)
$entry.ExternalAttributes = -2113929216 # 0100600 << 16 (regular file, rw-------)
$dexEntryName = "classes.dex"
$oldDex = $zip.GetEntry($dexEntryName)
if ($oldDex) { $oldDex.Delete() }
$dexEntry = [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
    $zip, $dex, $dexEntryName, [System.IO.Compression.CompressionLevel]::Optimal)
$dexEntry.ExternalAttributes = -2113929216
$zip.Dispose()

# ---- 4. Align + sign -------------------------------------------------------
$aligned = Join-Path $build "aligned.apk"
& (Join-Path $BuildTools "zipalign.exe") -f -p 4 $baseApk $aligned
if ($LASTEXITCODE -ne 0) { throw "zipalign failed" }

if (-not $Output) { $Output = Join-Path $root "vk-fast-android-$version-arm64.apk" }
$Output = [System.IO.Path]::GetFullPath($Output)

# Sign to an ASCII temp file first (Java tools and non-ASCII arguments are
# fragile), verify it, then move the finished APK to the requested path.
$signed = Join-Path $build "signed.apk"
$jarsigner = Join-Path $BuildTools "apksigner.bat"
& $jarsigner sign --ks $Keystore --ks-pass "pass:$keystorePass" --ks-key-alias $keystoreAlias --key-pass "pass:$keystorePass" `
    --v1-signing-enabled true --v2-signing-enabled true --out $signed $aligned
if ($LASTEXITCODE -ne 0) { throw "apksigner sign failed" }
$verify = & $jarsigner verify --verbose $signed 2>&1
$verifyCode = $LASTEXITCODE
if ($verifyCode -ne 0) { $verify | Out-Host; throw "apksigner verify failed" }
$verify | Select-Object -First 6 | Out-Host

if (Test-Path "$signed.idsig") { Remove-Item "$signed.idsig" -Force -ErrorAction SilentlyContinue }
if (Test-Path $Output) { Remove-Item $Output -Force -ErrorAction SilentlyContinue }
Move-Item $signed $Output -Force

$sizeMb = [math]::Round((Get-Item $Output).Length / 1MB, 1)
Write-Output "BUILT: $Output ($sizeMb MB)"
