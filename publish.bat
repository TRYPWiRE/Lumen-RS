@echo off
setlocal
cd /d "%~dp0"
rem Publishes the version built by build.bat:
rem   1. pushes the code, dist\app\latest.json (signed update info) and dist\plugins (signed plugins)
rem   2. creates GitHub release v<version> with the installer attached
rem   3. opens the App Updates bot so you can check the announcement before it's posted
rem Needs: git and the GitHub CLI (https://cli.github.com).

set REPO=TRYPWiRE/Lumen-RS
for /f "delims=" %%v in ('cargo run -q --release -p lumen-tools -- version') do set VER=%%v

if not exist "release\LumenSetup-%VER%.exe" (
    echo release\LumenSetup-%VER%.exe not found - run build.bat first.
    goto :error
)
if not exist "dist\app\latest.json.sig" (
    echo dist\app\latest.json.sig not found - run build.bat first.
    goto :error
)
where git >nul 2>nul || (echo Git not found - install it from https://git-scm.com & goto :error)
where gh >nul 2>nul || (echo GitHub CLI "gh" not found - install it from https://cli.github.com & goto :error)

rem --- safety: the private key must never be uploaded ---
git ls-files --error-unmatch keys\plugin_signing.key >nul 2>nul
if not errorlevel 1 (
    echo STOP: keys\plugin_signing.key is tracked by git. Run:  git rm --cached keys\plugin_signing.key
    goto :error
)

rem --- 1. Sign in to GitHub (first time only) ---
gh auth status >nul 2>nul
if errorlevel 1 (
    echo You're not signed in to GitHub yet. A browser window will open to sign in.
    gh auth login --hostname github.com --git-protocol https --web || goto :error
)
gh auth setup-git >nul 2>nul

rem --- 2. Connect this folder to %REPO% (first time only) ---
if not exist ".git" git init -b main || goto :error
git remote get-url origin >nul 2>nul
if errorlevel 1 (
    gh repo view %REPO% >nul 2>nul
    if errorlevel 1 (
        echo Creating public repo https://github.com/%REPO% ...
        gh repo create %REPO% --public --description "Lumen - a free, fast, Photoshop-style image editor (Rust)" || goto :error
    )
    git remote add origin https://github.com/%REPO%.git || goto :error
)
git config user.email >nul 2>nul
if errorlevel 1 (
    for /f "delims=" %%u in ('gh api user --jq .login') do (
        git config user.name "%%u"
        git config user.email "%%u@users.noreply.github.com"
    )
)

rem --- 3. Release first (so the installer link in latest.json works), then push the update info ---
gh release view v%VER% --repo %REPO% >nul 2>nul
if errorlevel 1 (
    rem everything except the update info, so no one is offered the update before the installer is uploaded
    git add -A || goto :error
    git rm -r -q --cached --ignore-unmatch dist/app >nul
    git commit -m "Lumen %VER%" >nul 2>nul
    git push -u origin HEAD:main || goto :error
    gh release create v%VER% "release\LumenSetup-%VER%.exe" --repo %REPO% --target main --title "Lumen %VER%" --notes "Lumen %VER%" || goto :error
) else (
    gh release upload v%VER% "release\LumenSetup-%VER%.exe" --repo %REPO% --clobber || goto :error
)
git add -A || goto :error
git commit -m "Publish Lumen %VER%" >nul 2>nul || echo Nothing new to commit.
git push -u origin HEAD:main || goto :error

echo.
echo Published Lumen %VER% to https://github.com/%REPO%
echo Installed copies will offer the update next time they start.

rem --- 4. Announce it with the App Updates bot (you check the post before it's sent) ---
set "BOTDIR=%UPDATESBOT_DIR%"
if not defined BOTDIR set "BOTDIR=%~dp0..\UpdatesBot"
if exist "%BOTDIR%\announce.py" (
    echo Opening the App Updates bot to announce Lumen %VER%...
    python "%BOTDIR%\announce.py" --app Lumen --version %VER% --url https://github.com/%REPO%/releases/tag/v%VER%
    if errorlevel 1 echo The bot didn't start - you can announce from its window later. Publishing itself worked.
) else (
    echo ^(App Updates bot not found at %BOTDIR% - set UPDATESBOT_DIR to its folder to announce automatically.^)
)
if not "%1"=="nopause" pause
exit /b 0
:error
echo.
echo Publishing stopped - see the message above.
if not "%1"=="nopause" pause
exit /b 1
