@echo off
setlocal
cd /d "%~dp0"
rem Builds Lumen: tests, plugins, the app, and the installer (release\LumenSetup-<version>.exe).
rem Needs Rust (https://rustup.rs) and, for the installer, Inno Setup 6 (https://jrsoftware.org/isdl.php).

where cargo >nul 2>nul || (echo Rust isn't installed - get it from https://rustup.rs, then run build.bat again. & goto :error)

echo === 1/6  Preparing ===
echo The first build compiles everything from scratch and can take 10-20 minutes. Later builds are much quicker.
echo Lines starting "warning:" are only advice from the compiler - the build carries on.
rustup target add wasm32-unknown-unknown >nul 2>nul
if not exist "keys\plugin_signing.key" (
    echo Making your signing keys ^(first time only^)...
    set LUMEN_MAKING_KEYS=1
    cargo run --release -p lumen-tools -- keygen || goto :error
    set LUMEN_MAKING_KEYS=
    echo.
    echo IMPORTANT: back up the "keys" folder somewhere safe ^(USB stick, password manager^).
    echo If keys\plugin_signing.key is lost you can't publish plugin or app updates that existing installs accept.
    echo.
)
for /f "delims=" %%v in ('cargo run -q --release -p lumen-tools -- version') do set VER=%%v
for /f "delims=-" %%v in ("%VER%") do set VERNUM=%%v
echo Building Lumen %VER%

echo === 2/6  Running tests ===
cargo test --release --workspace || goto :error

echo === 3/6  Building plugins ===
call build_plugins.bat nopause || goto :error

echo === 4/6  Building the app ===
cargo build --release -p lumen-app || goto :error
if exist "dist\Lumen" rmdir /s /q "dist\Lumen"
mkdir "dist\Lumen"
copy /y "target\release\Lumen.exe" "dist\Lumen\Lumen.exe" >nul || goto :error
copy /y "assets\fonts\UFL.txt" "dist\Lumen\FONT-LICENSE.txt" >nul

echo === 5/6  Building the installer (Inno Setup) ===
set ISCC=
if exist "%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe" set "ISCC=%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe"
if exist "%ProgramFiles%\Inno Setup 6\ISCC.exe" set "ISCC=%ProgramFiles%\Inno Setup 6\ISCC.exe"
if exist "%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe" set "ISCC=%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe"
if not defined ISCC (
    echo.
    echo Inno Setup 6 was not found, so no installer was made.
    echo Install it from https://jrsoftware.org/isdl.php and run build.bat again.
    echo The app itself is ready: dist\Lumen\Lumen.exe
    goto :done
)
"%ISCC%" /Qp /DMyAppVersion=%VER% /DMyAppVersionNum=%VERNUM% installer\lumen.iss || goto :error

echo === 6/6  Signing the update info ===
cargo run -q --release -p lumen-tools -- release "release\LumenSetup-%VER%.exe" %VER% || goto :error

echo.
echo Installer: release\LumenSetup-%VER%.exe
echo Test it, then run publish.bat to put this version on GitHub.
:done
if not "%1"=="nopause" pause
exit /b 0
:error
echo.
echo The build stopped - see the message above.
if not "%1"=="nopause" pause
exit /b 1
