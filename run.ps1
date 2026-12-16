# Builds and runs claude-term (release) using the user-level Rust + MinGW toolchains.
# -j 2: on low-memory machines more parallel rustc processes exhaust the page file ("os error 1455").
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:USERPROFILE\toolchains\winlibs\mingw64\bin;$env:PATH"
Set-Location $PSScriptRoot
cargo run --release -j 2
