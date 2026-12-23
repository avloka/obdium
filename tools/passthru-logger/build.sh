#!/bin/sh
# Cross-compiles both DLLs on Linux (needs mingw-w64).
set -e
cd "$(dirname "$0")"
mkdir -p dist
FLAGS="-O2 -Wall -shared -static -D__USE_MINGW_ANSI_STDIO=0 -Wl,--kill-at -Wl,--enable-stdcall-fixup"
i686-w64-mingw32-gcc $FLAGS -o dist/logger32.dll logger.c logger.def
x86_64-w64-mingw32-gcc $FLAGS -o dist/logger64.dll logger.c logger.def
cp install.ps1 Install.bat Uninstall.bat README.txt dist/
