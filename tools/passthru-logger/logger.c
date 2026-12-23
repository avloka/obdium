/* J2534 (PassThru 04.04) logger: sits between a diagnostic program and the real
 * driver, passes every call through unchanged and writes it to a text file. */
#include <windows.h>
#include <stdarg.h>
#include <stdio.h>

typedef unsigned long u32;
typedef struct {
    u32 ProtocolID, RxStatus, TxFlags, Timestamp, DataSize, ExtraDataIndex;
    unsigned char Data[4128];
} MSG_T;
typedef struct { u32 Parameter, Value; } SCONFIG;
typedef struct { u32 NumOfParams; SCONFIG *ConfigPtr; } SCONFIG_LIST;
typedef struct { u32 NumOfBytes; unsigned char *BytePtr; } SBYTE_ARRAY;

#define ERR_FAILED 0x07
#define ERR_TIMEOUT 0x09
#define ERR_BUFFER_EMPTY 0x10

static HINSTANCE self;
static HMODULE real;
static FILE *out;
static CRITICAL_SECTION lock;
static char load_error[80] = "";

/* name, parameters, arguments */
#define API(X) \
    X(Open, (void *n, u32 *dev), (n, dev)) \
    X(Close, (u32 dev), (dev)) \
    X(Connect, (u32 dev, u32 proto, u32 flags, u32 baud, u32 *ch), (dev, proto, flags, baud, ch)) \
    X(Disconnect, (u32 ch), (ch)) \
    X(ReadMsgs, (u32 ch, MSG_T *m, u32 *num, u32 timeout), (ch, m, num, timeout)) \
    X(WriteMsgs, (u32 ch, MSG_T *m, u32 *num, u32 timeout), (ch, m, num, timeout)) \
    X(StartPeriodicMsg, (u32 ch, MSG_T *m, u32 *id, u32 interval), (ch, m, id, interval)) \
    X(StopPeriodicMsg, (u32 ch, u32 id), (ch, id)) \
    X(StartMsgFilter, (u32 ch, u32 type, MSG_T *mask, MSG_T *pat, MSG_T *flow, u32 *id), (ch, type, mask, pat, flow, id)) \
    X(StopMsgFilter, (u32 ch, u32 id), (ch, id)) \
    X(SetProgrammingVoltage, (u32 dev, u32 pin, u32 mv), (dev, pin, mv)) \
    X(ReadVersion, (u32 dev, char *fw, char *dll, char *api), (dev, fw, dll, api)) \
    X(GetLastError, (char *text), (text)) \
    X(Ioctl, (u32 ch, u32 id, void *in, void *outp), (ch, id, in, outp))

#define DECL(name, params, args) typedef long (WINAPI *name##_fn) params; static name##_fn p##name;
API(DECL)

static void line(const char *fmt, ...) {
    SYSTEMTIME t;
    va_list ap;
    if (!out) return;
    GetLocalTime(&t);
    fprintf(out, "%02d:%02d:%02d.%03d [%lu] ", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, GetCurrentThreadId());
    va_start(ap, fmt);
    vfprintf(out, fmt, ap);
    va_end(ap);
    fputc('\n', out);
    fflush(out);
}

static void msg(const char *tag, const MSG_T *m) {
    u32 i, n;
    if (!out || !m) return;
    n = m->DataSize > sizeof m->Data ? sizeof m->Data : m->DataSize;
    EnterCriticalSection(&lock);
    fprintf(out, "    %s proto=%lu rx=0x%lX tx=0x%lX ts=%lu len=%lu:", tag, m->ProtocolID, m->RxStatus, m->TxFlags, m->Timestamp, m->DataSize);
    for (i = 0; i < n; i++) fprintf(out, " %02X", m->Data[i]);
    fputc('\n', out);
    fflush(out);
    LeaveCriticalSection(&lock);
}

static void open_log(void) {
    wchar_t dir[MAX_PATH], path[MAX_PATH + 80];
    SYSTEMTIME t;
    DWORD n = GetEnvironmentVariableW(L"PUBLIC", dir, MAX_PATH - 40);
    if (!n || n >= MAX_PATH - 40) wcscpy(dir, L"C:\\Users\\Public");
    wcscat(dir, L"\\Documents\\PassThruLog");
    CreateDirectoryW(dir, NULL);
    GetLocalTime(&t);
    swprintf(path, MAX_PATH + 80, L"%ls\\passthru-%04d%02d%02d-%02d%02d%02d-%lu.log", dir,
             t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, GetCurrentProcessId());
    out = _wfopen(path, L"a");
}

/* The real driver's path is in logger.ini next to this DLL. */
static void load_real(void) {
    wchar_t ini[MAX_PATH], path[MAX_PATH], *slash;
    static int done;
    EnterCriticalSection(&lock);
    if (!done) {
        done = 1;
        open_log();
        GetModuleFileNameW(self, ini, MAX_PATH);
        slash = wcsrchr(ini, L'\\');
        if (slash) wcscpy(slash + 1, L"logger.ini");
        GetPrivateProfileStringW(L"logger", L"driver", L"", path, MAX_PATH, ini);
        real = path[0] ? LoadLibraryExW(path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH) : NULL;
        if (!real) {
            snprintf(load_error, sizeof load_error, "Logger could not load the real driver (error %lu)", GetLastError());
            line("%s: %ls", load_error, path);
        } else {
#define LOAD(name, params, args) p##name = (name##_fn)(void *)GetProcAddress(real, "PassThru" #name);
            API(LOAD)
            line("driver %ls", path);
        }
    }
    LeaveCriticalSection(&lock);
}

#define READY(name) load_real(); if (!p##name) { line("PassThru" #name " not available"); return ERR_FAILED; }
#define EXPORT long WINAPI

EXPORT PassThruOpen(void *n, u32 *dev) {
    long r; READY(Open)
    r = pOpen(n, dev);
    line("Open name=%s -> %ld dev=%lu", n ? (char *)n : "(null)", r, dev ? *dev : 0);
    return r;
}
EXPORT PassThruClose(u32 dev) {
    long r; READY(Close)
    r = pClose(dev);
    line("Close dev=%lu -> %ld", dev, r);
    return r;
}
EXPORT PassThruConnect(u32 dev, u32 proto, u32 flags, u32 baud, u32 *ch) {
    long r; READY(Connect)
    r = pConnect(dev, proto, flags, baud, ch);
    line("Connect dev=%lu proto=%lu flags=0x%lX baud=%lu -> %ld ch=%lu", dev, proto, flags, baud, r, ch ? *ch : 0);
    return r;
}
EXPORT PassThruDisconnect(u32 ch) {
    long r; READY(Disconnect)
    r = pDisconnect(ch);
    line("Disconnect ch=%lu -> %ld", ch, r);
    return r;
}
EXPORT PassThruReadMsgs(u32 ch, MSG_T *m, u32 *num, u32 timeout) {
    long r; u32 i, got; READY(ReadMsgs)
    r = pReadMsgs(ch, m, num, timeout);
    got = num ? *num : 0;
    /* Programs poll constantly; empty reads would drown the log. */
    if (got == 0 && (r == 0 || r == ERR_TIMEOUT || r == ERR_BUFFER_EMPTY)) return r;
    EnterCriticalSection(&lock);
    line("Read ch=%lu -> %ld count=%lu", ch, r, got);
    for (i = 0; m && i < got; i++) msg("<", &m[i]);
    LeaveCriticalSection(&lock);
    return r;
}
EXPORT PassThruWriteMsgs(u32 ch, MSG_T *m, u32 *num, u32 timeout) {
    long r; u32 i, asked; READY(WriteMsgs)
    asked = num ? *num : 0;
    EnterCriticalSection(&lock);
    line("Write ch=%lu count=%lu timeout=%lu", ch, asked, timeout);
    for (i = 0; m && i < asked; i++) msg(">", &m[i]);
    LeaveCriticalSection(&lock);
    r = pWriteMsgs(ch, m, num, timeout);
    line("Write ch=%lu -> %ld sent=%lu", ch, r, num ? *num : 0);
    return r;
}
EXPORT PassThruStartPeriodicMsg(u32 ch, MSG_T *m, u32 *id, u32 interval) {
    long r; READY(StartPeriodicMsg)
    r = pStartPeriodicMsg(ch, m, id, interval);
    EnterCriticalSection(&lock);
    line("StartPeriodic ch=%lu every=%lums -> %ld id=%lu", ch, interval, r, id ? *id : 0);
    msg(">", m);
    LeaveCriticalSection(&lock);
    return r;
}
EXPORT PassThruStopPeriodicMsg(u32 ch, u32 id) {
    long r; READY(StopPeriodicMsg)
    r = pStopPeriodicMsg(ch, id);
    line("StopPeriodic ch=%lu id=%lu -> %ld", ch, id, r);
    return r;
}
EXPORT PassThruStartMsgFilter(u32 ch, u32 type, MSG_T *mask, MSG_T *pat, MSG_T *flow, u32 *id) {
    long r; READY(StartMsgFilter)
    r = pStartMsgFilter(ch, type, mask, pat, flow, id);
    EnterCriticalSection(&lock);
    line("StartFilter ch=%lu type=%lu -> %ld id=%lu", ch, type, r, id ? *id : 0);
    msg("mask", mask);
    msg("pattern", pat);
    msg("flow", flow);
    LeaveCriticalSection(&lock);
    return r;
}
EXPORT PassThruStopMsgFilter(u32 ch, u32 id) {
    long r; READY(StopMsgFilter)
    r = pStopMsgFilter(ch, id);
    line("StopFilter ch=%lu id=%lu -> %ld", ch, id, r);
    return r;
}
EXPORT PassThruSetProgrammingVoltage(u32 dev, u32 pin, u32 mv) {
    long r; READY(SetProgrammingVoltage)
    r = pSetProgrammingVoltage(dev, pin, mv);
    line("SetProgrammingVoltage dev=%lu pin=%lu mv=%lu -> %ld", dev, pin, mv, r);
    return r;
}
EXPORT PassThruReadVersion(u32 dev, char *fw, char *dll, char *api) {
    long r; READY(ReadVersion)
    r = pReadVersion(dev, fw, dll, api);
    if (r == 0) line("ReadVersion fw=%s dll=%s api=%s", fw, dll, api);
    else line("ReadVersion -> %ld", r);
    return r;
}
EXPORT PassThruGetLastError(char *text) {
    long r;
    load_real();
    if (!pGetLastError) {
        if (text) strcpy(text, load_error);
        return 0;
    }
    r = pGetLastError(text);
    line("GetLastError: %s", r == 0 && text ? text : "?");
    return r;
}
EXPORT PassThruIoctl(u32 ch, u32 id, void *in, void *outp) {
    long r; u32 i; READY(Ioctl)
    r = pIoctl(ch, id, in, outp);
    EnterCriticalSection(&lock);
    line("Ioctl ch=%lu id=0x%lX -> %ld", ch, id, r);
    if ((id == 1 || id == 2) && in) { /* GET_CONFIG, SET_CONFIG */
        SCONFIG_LIST *l = in;
        for (i = 0; l->ConfigPtr && i < l->NumOfParams; i++)
            line("    param 0x%lX = %lu", l->ConfigPtr[i].Parameter, l->ConfigPtr[i].Value);
    } else if (id == 3 && outp && r == 0) { /* READ_VBATT */
        line("    battery %lu mV", *(u32 *)outp);
    } else if (id == 4) { /* FIVE_BAUD_INIT */
        SBYTE_ARRAY *a = in, *b = outp;
        if (a && a->BytePtr) for (i = 0; i < a->NumOfBytes; i++) line("    > %02X", a->BytePtr[i]);
        if (r == 0 && b && b->BytePtr) for (i = 0; i < b->NumOfBytes; i++) line("    < %02X", b->BytePtr[i]);
    } else if (id == 5) { /* FAST_INIT */
        msg(">", in);
        if (r == 0) msg("<", outp);
    }
    LeaveCriticalSection(&lock);
    return r;
}

BOOL WINAPI DllMain(HINSTANCE h, DWORD reason, LPVOID reserved) {
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        self = h;
        InitializeCriticalSection(&lock);
        DisableThreadLibraryCalls(h);
    }
    return TRUE;
}
