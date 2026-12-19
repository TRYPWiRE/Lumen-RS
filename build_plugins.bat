@echo off
setlocal enabledelayedexpansion
cd /d "%~dp0"
rem Builds every plugin in plugins\ to WebAssembly, signs it, makes its preview animation, and updates the
rem signed catalogue in dist\plugins. Run publish_plugins.bat afterwards to put them online.

where cargo >nul 2>nul || (echo Rust isn't installed - get it from https://rustup.rs and run this again. & goto :error)
rustup target add wasm32-unknown-unknown >nul 2>nul
if not exist "keys\plugin_signing.key" (
    echo Making your signing keys ^(first time only^)...
    set LUMEN_MAKING_KEYS=1
    cargo run --release -p lumen-tools -- keygen || goto :error
    set LUMEN_MAKING_KEYS=
)

for /d %%P in (plugins\*) do (
    if exist "%%P\manifest.json" (
        set "NAME=%%~nxP"
        set "CRATE=!NAME:-=_!"
        echo === Building plugin !NAME! ===
        cargo build --profile plugin -p !NAME! --target wasm32-unknown-unknown || goto :error
        cargo run -q --release -p lumen-tools -- plugin "%%P" "target\wasm32-unknown-unknown\plugin\!CRATE!.wasm" || goto :error
    )
)
echo.
echo Plugins are signed and ready in dist\plugins. Run publish_plugins.bat to publish them.
if "%1"=="" pause
exit /b 0
:error
echo.
echo Building plugins stopped - see the message above.
if "%1"=="" pause
exit /b 1
