/* Stand-in driver for the test: answers one request. */
#include <windows.h>
#include <string.h>
typedef unsigned long u32;
typedef struct { u32 p, rx, tx, ts, len, extra; unsigned char d[4128]; } MSG_T;
__declspec(dllexport) long WINAPI PassThruOpen(void *n, u32 *d) { *d = 7; return 0; }
__declspec(dllexport) long WINAPI PassThruClose(u32 d) { return 0; }
__declspec(dllexport) long WINAPI PassThruWriteMsgs(u32 c, MSG_T *m, u32 *n, u32 t) { return 0; }
__declspec(dllexport) long WINAPI PassThruReadMsgs(u32 c, MSG_T *m, u32 *n, u32 t) {
    static int calls;
    if (calls++) { *n = 0; return 0x10; }
    memset(m, 0, 24); m->p = 6; m->len = 7; memcpy(m->d, "\0\0\x07\xE8\x58\x00\x00", 7); *n = 1; return 0;
}
