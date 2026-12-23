/* Loads the logger the way a diagnostic program would. */
#include <windows.h>
#include <stdio.h>
#include <string.h>
typedef unsigned long u32;
typedef struct { u32 p, rx, tx, ts, len, extra; unsigned char d[4128]; } MSG_T;
int main(int argc, char **argv) {
    HMODULE h = LoadLibraryA(argv[1]);
    if (!h) { printf("load failed %lu\n", GetLastError()); return 1; }
    long (WINAPI *open)(void *, u32 *) = (void *)GetProcAddress(h, "PassThruOpen");
    long (WINAPI *wr)(u32, MSG_T *, u32 *, u32) = (void *)GetProcAddress(h, "PassThruWriteMsgs");
    long (WINAPI *rd)(u32, MSG_T *, u32 *, u32) = (void *)GetProcAddress(h, "PassThruReadMsgs");
    long (WINAPI *close)(u32) = (void *)GetProcAddress(h, "PassThruClose");
    u32 dev = 0, n = 1;
    static MSG_T m;
    if (open(NULL, &dev) != 0 || dev != 7) return 2;
    m.p = 6; m.len = 6; memcpy(m.d, "\0\0\x07\xE0\x18\x02", 6);
    if (wr(1, &m, &n, 100) != 0) return 3;
    n = 1;
    if (rd(1, &m, &n, 100) != 0 || n != 1 || m.d[4] != 0x58) return 4;
    n = 1;
    if (rd(1, &m, &n, 0) != 0x10) return 5;
    if (close(dev) != 0) return 6;
    puts("ok");
    return 0;
}
