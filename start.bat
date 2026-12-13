@echo off
setlocal DisableDelayedExpansion
pushd "%~dp0" || exit /b 1

if exist "%~dp0scripts\cargo.cmd" (
    call "%~dp0scripts\cargo.cmd" build -p game-helper-desktop --release --locked --target-dir target
) else (
    cargo build -p game-helper-desktop --release --locked --target-dir target
)
set "GH_BUILD_EXIT=%ERRORLEVEL%"
popd
if not "%GH_BUILD_EXIT%"=="0" exit /b %GH_BUILD_EXIT%

start "" "%~dp0target\release\game-helper.exe" --app-root "%~dp0." %*
