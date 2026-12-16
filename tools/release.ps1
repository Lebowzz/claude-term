# Builds the release app, then the installer that embeds it, and writes dist\Scuttle-Setup.exe + its SHA-256.
$ErrorActionPreference = "Stop"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:USERPROFILE\toolchains\winlibs\mingw64\bin;$env:PATH"
Set-Location "$PSScriptRoot\.."
cargo build --release -j 2; if ($LASTEXITCODE) { throw "app build failed" }
Push-Location installer; cargo build --release -j 2; $rc = $LASTEXITCODE; Pop-Location; if ($rc) { throw "installer build failed" }
New-Item -ItemType Directory dist -Force | Out-Null
Copy-Item installer\target\release\scuttle-setup.exe dist\Scuttle-Setup.exe -Force
$hash = (Get-FileHash dist\Scuttle-Setup.exe -Algorithm SHA256).Hash.ToLower()
"$hash  Scuttle-Setup.exe" | Set-Content dist\Scuttle-Setup.exe.sha256 -Encoding ascii
"{0}  ({1:n1} MB)" -f $hash, ((Get-Item dist\Scuttle-Setup.exe).Length / 1MB)
