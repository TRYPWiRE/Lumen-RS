@echo off
setlocal
cd /d "%~dp0"
rem ONE CLICK: builds and publishes a new Lumen version so every installed copy auto-updates.
rem   1. bump the version below (or in Cargo.toml) - every release needs a new number
rem   2. double-click release.bat
rem It runs the tests, builds every plugin (signed), the app and the installer (signed update info),
rem then publishes the code, the plugins and the GitHub release, and opens the App Updates bot.
rem Needs (first time only): Rust, Git, the GitHub CLI and Inno Setup 6 - build.bat and publish.bat say where to get them.

for /f "delims=" %%v in ('cargo run -q --release -p lumen-tools -- version') do set VER=%%v
echo ============================================================
echo   Releasing Lumen %VER%
echo ============================================================
echo.
echo Is %VER% a NEW version number? Installed copies only update to a higher number.
choice /c YN /m "Carry on with %VER%"
if errorlevel 2 (
    echo Change "version" in Cargo.toml [workspace.package], then run release.bat again.
    goto :stopped
)

echo.
echo ===== Step 1 of 2: building (tests, plugins, app, installer) =====
call build.bat nopause
if errorlevel 1 goto :error
if not exist "release\LumenSetup-%VER%.exe" (
    echo The installer wasn't made ^(is Inno Setup 6 installed?^) - nothing was published.
    goto :error
)

echo.
echo ===== Step 2 of 2: publishing to GitHub =====
call publish.bat nopause
if errorlevel 1 goto :error

echo.
echo ============================================================
echo   Lumen %VER% is out. Installed copies will offer the update
echo   the next time they start, and new plugins show up in
echo   Plugins ^> Plugins... straight away.
echo ============================================================
pause
exit /b 0
:error
echo.
echo The release stopped - see the message above. Nothing after that point was done.
:stopped
pause
exit /b 1
