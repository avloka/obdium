#!/bin/sh
set -e
cd "$(dirname "$0")"
for p in "32 i686" "64 x86_64"; do
  set -- $p
  $2-w64-mingw32-gcc -O1 -static -shared -Wl,--kill-at -o fake$1.dll fake.c
  $2-w64-mingw32-gcc -O1 -static -o harness$1.exe harness.c
done
