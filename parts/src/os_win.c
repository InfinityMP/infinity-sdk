// SPDX-License-Identifier: MIT
// os.h on Windows.
#include "os.h"

#include <stdlib.h>
#include <string.h>
#include <wchar.h>

enum { PATH_CAP = 1024 };

// ---- threads
struct InfpOsThread { HANDLE h; void (*fn)(void *); void *arg; };

static DWORD WINAPI joined_main(LPVOID p) {
    InfpOsThread *t = p;
    t->fn(t->arg);
    return 0;
}

InfpOsThread *infp_os_thread_new(void (*fn)(void *arg), void *arg) {
    InfpOsThread *t = malloc(sizeof *t);
    if (!t) return NULL;
    t->fn = fn, t->arg = arg;
    t->h = CreateThread(NULL, 0, joined_main, t, 0, NULL);
    if (!t->h) { free(t); return NULL; }
    return t;
}

void infp_os_thread_join(InfpOsThread *t) {
    if (!t) return;
    WaitForSingleObject(t->h, INFINITE);   // signalled also when the process's end took the thread first
    CloseHandle(t->h);
    free(t);
}

// ---- files
static int to_wide(const char *s, wchar_t *out, int cap) {
    return MultiByteToWideChar(CP_UTF8, 0, s, -1, out, cap) > 0;
}

int infp_os_exe_path(char *out, size_t cap, const char *name) {
    wchar_t path[MAX_PATH];
    DWORD n = GetModuleFileNameW(NULL, path, MAX_PATH);
    if (!n || n >= MAX_PATH) return 0;
    for (DWORD i = n; i > 0; i--) {
        if (path[i - 1] == L'\\' || path[i - 1] == L'/') { path[i] = 0; break; }
    }
    int len = WideCharToMultiByte(CP_UTF8, 0, path, -1, out, (int)cap, NULL, NULL);
    if (len <= 0) return 0;
    size_t at = (size_t)len - 1, nl = strlen(name);
    if (at + nl + 1 > cap) return 0;
    memcpy(out + at, name, nl + 1);
    return 1;
}

long infp_os_read_file(const char *path, void *buf, size_t cap) {
    wchar_t w[MAX_PATH];
    if (!to_wide(path, w, MAX_PATH)) return -1;
    HANDLE fh = CreateFileW(w, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    if (fh == INVALID_HANDLE_VALUE) return -1;
    DWORD got = 0;
    ReadFile(fh, buf, (DWORD)cap, &got, NULL);
    CloseHandle(fh);
    return (long)got;
}

int infp_os_mkdirs(const char *dir) {
    wchar_t w[PATH_CAP];
    if (!dir || !dir[0] || !to_wide(dir, w, PATH_CAP)) return 0;
    for (wchar_t *p = w + 1; *p; p++) {
        if (*p != L'\\' && *p != L'/') continue;
        if (p[-1] == L':') continue;   // "C:\"
        wchar_t keep = *p;
        *p = 0;
        CreateDirectoryW(w, NULL);
        *p = keep;
    }
    CreateDirectoryW(w, NULL);
    DWORD attr = GetFileAttributesW(w);
    return attr != INVALID_FILE_ATTRIBUTES && (attr & FILE_ATTRIBUTE_DIRECTORY);
}

int infp_os_write_private(const char *path, const void *data, size_t n) {
    wchar_t w[PATH_CAP], tmp[PATH_CAP + 8];
    if (!path || !to_wide(path, w, PATH_CAP)) return 0;
    _snwprintf(tmp, PATH_CAP + 8, L"%ls.tmp", w);
    tmp[PATH_CAP + 7] = 0;
    HANDLE h = CreateFileW(tmp, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (h == INVALID_HANDLE_VALUE) return 0;
    int ok = 1;
    for (size_t at = 0; ok && at < n;) {
        DWORD k = 0, want = n - at > 0x100000 ? 0x100000 : (DWORD)(n - at);
        ok = WriteFile(h, (const char *)data + at, want, &k, NULL) && k;
        at += k;
    }
    ok = ok && FlushFileBuffers(h);   // on the disk before it takes the old file's place
    CloseHandle(h);
    ok = ok && MoveFileExW(tmp, w, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH);
    if (!ok) DeleteFileW(tmp);
    return ok;
}

int infp_os_remove(const char *path) {
    wchar_t w[PATH_CAP];
    if (!path || !to_wide(path, w, PATH_CAP)) return 0;
    return DeleteFileW(w) || GetLastError() == ERROR_FILE_NOT_FOUND || GetLastError() == ERROR_PATH_NOT_FOUND;
}

static int wide(const char *s, wchar_t *out, int cap) { return s && MultiByteToWideChar(CP_UTF8, 0, s, -1, out, cap) > 0; }
static int narrow(const wchar_t *s, char *out, size_t cap) {
    return WideCharToMultiByte(CP_UTF8, 0, s, -1, out, (int)cap, NULL, NULL) > 0;
}

FILE *infp_os_fopen(const char *path, const char *mode) {
    wchar_t p[MAX_PATH * 2], m[16];
    if (!wide(path, p, MAX_PATH * 2) || !wide(mode, m, 16)) return NULL;
    return _wfopen(p, m);
}

static int64_t unix_seconds(FILETIME t) {
    uint64_t v = ((uint64_t)t.dwHighDateTime << 32) | t.dwLowDateTime;   // 100 ns since 1601
    return (int64_t)(v / 10000000ull) - 11644473600ll;
}

int infp_os_list_dir(const char *dir, InfpOsDirEntry *out, int cap) {
    char pattern[MAX_PATH * 2];
    wchar_t w[MAX_PATH * 2];
    snprintf(pattern, sizeof pattern, "%s\\*", dir);
    if (!wide(pattern, w, MAX_PATH * 2)) return -1;
    WIN32_FIND_DATAW fd;
    HANDLE h = FindFirstFileW(w, &fd);
    if (h == INVALID_HANDLE_VALUE) return GetLastError() == ERROR_FILE_NOT_FOUND ? 0 : -1;
    int n = 0;
    do {
        if (!wcscmp(fd.cFileName, L".") || !wcscmp(fd.cFileName, L"..")) continue;
        if (n >= cap) break;
        InfpOsDirEntry *e = &out[n];
        if (!narrow(fd.cFileName, e->name, sizeof e->name)) continue;
        e->dir = (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
        e->size = e->dir ? 0 : ((uint64_t)fd.nFileSizeHigh << 32) | fd.nFileSizeLow;
        e->mtime = unix_seconds(fd.ftLastWriteTime);
        n++;
    } while (FindNextFileW(h, &fd));
    FindClose(h);
    return n;
}

int infp_os_desktop_dir(char *out, size_t cap) {
    typedef HRESULT(WINAPI * GetPath)(HWND, int, HANDLE, DWORD, LPWSTR);
    HMODULE shell = LoadLibraryW(L"shell32.dll");
    GetPath get = shell ? (GetPath)(void *)GetProcAddress(shell, "SHGetFolderPathW") : NULL;
    wchar_t path[MAX_PATH];
    int ok = get && get(NULL, 0x0010 /* CSIDL_DESKTOPDIRECTORY */, NULL, 0, path) == S_OK && narrow(path, out, cap);
    DWORD attr = ok ? GetFileAttributesW(path) : INVALID_FILE_ATTRIBUTES;
    return ok && attr != INVALID_FILE_ATTRIBUTES && (attr & FILE_ATTRIBUTE_DIRECTORY);
}

int infp_os_show_file(const char *path) {
    wchar_t p[MAX_PATH * 2], cmd[MAX_PATH * 2 + 64];
    if (!wide(path, p, MAX_PATH * 2)) return 0;
    swprintf(cmd, sizeof cmd / sizeof cmd[0], L"explorer.exe /select,\"%ls\"", p);
    STARTUPINFOW si = {.cb = sizeof si};
    PROCESS_INFORMATION pi;
    if (!CreateProcessW(NULL, cmd, NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi)) return 0;
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return 1;
}

int infp_os_user_name(char *out, size_t cap) {
    wchar_t w[256];
    DWORD n = GetEnvironmentVariableW(L"USERNAME", w, 256);
    return n > 0 && n < 256 && narrow(w, out, cap);
}

int infp_os_os_text(char *out, size_t cap) {
    typedef LONG(WINAPI * GetVersion)(OSVERSIONINFOW *);
    HMODULE nt = GetModuleHandleW(L"ntdll.dll");
    GetVersion get = nt ? (GetVersion)(void *)GetProcAddress(nt, "RtlGetVersion") : NULL;
    OSVERSIONINFOW v = {.dwOSVersionInfoSize = sizeof v};
    if (!get || get(&v) != 0) return 0;
    // Windows 11 still says 10.0: its builds start at 22000
    const char *name = v.dwMajorVersion == 10 && v.dwBuildNumber >= 22000 ? "11" : v.dwMajorVersion == 10 ? "10" : "";
    snprintf(out, cap, "Windows %s %lu.%lu.%lu", name, v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber);
    return 1;
}

// ---- the environment
int infp_os_getenv(const char *name, char *buf, size_t cap) {
    if (!GetEnvironmentVariableA(name, NULL, 0)) return 0;
    if (buf && cap) {
        buf[0] = 0;
        GetEnvironmentVariableA(name, buf, (DWORD)cap);
    }
    return 1;
}

static int env_dir(const wchar_t *var, char *out, size_t cap, const char *app) {
    wchar_t w[PATH_CAP];
    DWORD n = GetEnvironmentVariableW(var, w, PATH_CAP);
    if (!n || n >= PATH_CAP) return 0;
    char base[PATH_CAP * 3];
    if (!WideCharToMultiByte(CP_UTF8, 0, w, -1, base, sizeof base, NULL, NULL)) return 0;
    return snprintf(out, cap, "%s\\%s\\", base, app) < (int)cap;
}

int infp_os_user_data_dir(char *out, size_t cap, const char *app) { return env_dir(L"LOCALAPPDATA", out, cap, app); }

// ---- programs
unsigned long infp_os_process_id(void) { return GetCurrentProcessId(); }

int infp_os_spawn(const char *exe, const char *args) {
    uintptr_t proc;
    int ok = infp_os_spawn_proc(exe, args, &proc);
    infp_os_proc_close(proc);
    return ok;
}

int infp_os_proc_ended(uintptr_t proc, long *code) {
    DWORD c;
    if (!proc) return -1;
    if (WaitForSingleObject((HANDLE)proc, 0) != WAIT_OBJECT_0) return 0;
    if (code) *code = GetExitCodeProcess((HANDLE)proc, &c) ? (long)c : -1;
    return 1;
}

void infp_os_proc_close(uintptr_t proc) {
    if (proc) CloseHandle((HANDLE)proc);
}

int infp_os_spawn_proc(const char *exe, const char *args, uintptr_t *proc) {
    *proc = 0;
    wchar_t wexe[520], wdir[520], wline[1400], wargs[800];
    if (!MultiByteToWideChar(CP_UTF8, 0, exe, -1, wexe, 520) || !MultiByteToWideChar(CP_UTF8, 0, args ? args : "", -1, wargs, 800))
        return 0;
    if (_snwprintf(wline, 1400, L"\"%ls\" %ls", wexe, wargs) < 0) return 0;
    wline[1399] = 0;
    wcscpy(wdir, wexe);
    wchar_t *slash = wcsrchr(wdir, L'\\'), *fwd = wcsrchr(wdir, L'/');
    if (fwd > slash) slash = fwd;
    if (slash) *slash = 0;
    STARTUPINFOW si = {.cb = sizeof si};
    PROCESS_INFORMATION pi;
    if (!CreateProcessW(wexe, wline, NULL, NULL, FALSE, DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP, NULL, slash ? wdir : NULL, &si, &pi))
        return 0;
    CloseHandle(pi.hThread);
    *proc = (uintptr_t)pi.hProcess;
    return 1;
}

int infp_os_open_url(const char *url) {
    if (!url || (strncmp(url, "https://", 8) && strncmp(url, "http://", 7))) return 0;   // an address, never a file or a program
    char quiet[8] = "";
    if (infp_os_getenv("INFINITY_NO_BROWSER", quiet, sizeof quiet) && quiet[0]) return 0;   // tests: never the real browser
    wchar_t w[4096];
    if (!to_wide(url, w, 4096)) return 0;
    typedef HINSTANCE(WINAPI * ShellExecuteFn)(HWND, LPCWSTR, LPCWSTR, LPCWSTR, LPCWSTR, INT);
    HMODULE lib = LoadLibraryW(L"shell32.dll");
    ShellExecuteFn run = lib ? (ShellExecuteFn)(void *)GetProcAddress(lib, "ShellExecuteW") : NULL;
    return run && (INT_PTR)run(NULL, L"open", w, NULL, NULL, SW_SHOWNORMAL) > 32;
}
