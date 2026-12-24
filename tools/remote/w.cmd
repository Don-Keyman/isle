@echo off
rem usage: w.cmd <name> <cargo args...>
rem Syncs in\<name>.tar into w\<name>\src (content-compared, so cargo stays incremental) and runs cargo there.
setlocal
call "%~dp0env.cmd"
set "NAME=%~1"
if "%NAME%"=="" (echo usage: w.cmd name cargo-args & exit /b 2)
set "W=%ISLE_ROOT%\w\%NAME%"
set "CARGO_TARGET_DIR=%W%\target"
if exist "%ISLE_ROOT%\in\%NAME%.tar" (
  python "%~dp0sync.py" "%ISLE_ROOT%\in\%NAME%.tar" "%W%\src" || exit /b 3
)
if not exist "%W%\src" (echo no source for %NAME% & exit /b 4)
cd /d "%W%\src"
for /f "tokens=1,* delims= " %%a in ("%*") do set "REST=%%b"
if "%REST%"=="" exit /b 0
cargo %REST%
