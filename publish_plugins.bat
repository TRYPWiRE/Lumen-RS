@echo off
setlocal
cd /d "%~dp0"
rem Publishes the plugins built by build_plugins.bat: commits + pushes dist\plugins (the signed catalogue,
rem the packages and their previews). Installed copies of Lumen see them the next time the Plugins window opens.

where git >nul 2>nul || (echo Git not found - install it from https://git-scm.com & goto :error)
if not exist "dist\plugins\catalogue.json" (echo Run build_plugins.bat first. & goto :error)
cargo run -q --release -p lumen-tools -- catalogue || goto :error
git add dist/plugins || goto :error
git commit -m "Update plugins" || echo Nothing new to commit.
git push origin HEAD:main || goto :error
echo.
echo Plugins published.
pause
exit /b 0
:error
echo.
echo Publishing stopped - see the message above.
pause
exit /b 1
