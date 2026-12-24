@echo off
rem Puts the self-contained Rust toolchain on PATH for this shell only.
rem This file lies in <root>\tools. ISLE_ROOT, if set, wins.
if not defined ISLE_ROOT for %%i in ("%~dp0..") do set "ISLE_ROOT=%%~fi"
set "RUSTUP_HOME=%ISLE_ROOT%\.toolchain\rustup"
set "CARGO_HOME=%ISLE_ROOT%\.toolchain\cargo"
rem shim\dlltool.exe is a copy of the toolchain's llvm-ar.exe (it acts as llvm-dlltool under that name).
rem rustc needs a dlltool for raw-dylib imports on the gnu target, and the bundled GNU one cannot run without as.exe.
set "PATH=%CARGO_HOME%\bin;%ISLE_ROOT%\.toolchain\shim;%PATH%"
