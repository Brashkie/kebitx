/* See watch.h. Each system has its own way to say it: Windows' process functions, Linux's and
 * Android's /proc, and libproc on macOS. No library but the system's, and no permission is asked. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE
#endif
#include "watch.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* What was read of a program the last time, to know what it did since. */
typedef struct {
    uint64_t id, cpu, reads, writes; /* cpu in units of 100 nanoseconds */
} Before;

static struct {
    Before of[WATCH_KINDS];
    uint64_t busy, all;  /* the processor's, in any unit */
    double at;           /* seconds */
    int known;
} last;

/* A program found now, before it is compared with the last time. */
typedef struct {
    uint64_t id, cpu, reads, writes, memory;
    double open_for;
    int threads;
} Found;

/* Puts in `out` what was found: of two of a kind, the one with more memory is the game, and the other
 * what opened it. */
static void keep(Found best[WATCH_KINDS], WatchKind kind, const Found *f) {
    if (!best[kind].id || f->memory > best[kind].memory) best[kind] = *f;
}

static void compare(Watch *out, const Found best[WATCH_KINDS], double now) {
    double since = now - last.at;
    for (int i = 0; i < WATCH_KINDS; i++) {
        const Found *f = &best[i];
        WatchOne *one = &out->each[i];
        const Before *b = &last.of[i];
        one->cpu = one->gpu = -1;
        one->there = f->id != 0;
        if (f->id) {
            one->memory = f->memory;
            one->threads = f->threads;
            one->open_for = f->open_for;
            if (last.known && since > 0.05 && b->id == f->id && f->cpu >= b->cpu) {
                one->cpu = (double)(f->cpu - b->cpu) / 1e7 / since / (out->cores > 0 ? out->cores : 1) * 100;
                if (one->cpu > 100) one->cpu = 100;
                one->reads = f->reads >= b->reads ? (uint64_t)((double)(f->reads - b->reads) / since) : 0;
                one->writes = f->writes >= b->writes ? (uint64_t)((double)(f->writes - b->writes) / since) : 0;
            }
        }
        last.of[i] = (Before){f->id, f->cpu, f->reads, f->writes};
    }
    last.at = now;
    last.known = 1;
}

static void whole_cpu(Watch *out, uint64_t busy, uint64_t all) {
    out->cpu = last.known && all > last.all && busy >= last.busy ? (double)(busy - last.busy) * 100 / (double)(all - last.all) : -1;
    if (out->cpu > 100) out->cpu = 100;
    last.busy = busy;
    last.all = all;
}

#ifdef _WIN32
/* ---------- Windows ---------- */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <pdh.h>
#include <pdhmsg.h>
#include <psapi.h>
#include <tlhelp32.h>

/* PROCESS_MEMORY_COUNTERS_EX2, which not every compiler's headers have yet. */
typedef struct {
    PROCESS_MEMORY_COUNTERS_EX old;
    SIZE_T private_here;
    ULONG64 shared_asked;
} Counters;

static uint64_t whole(FILETIME t) { return (uint64_t)t.dwHighDateTime << 32 | t.dwLowDateTime; }

/* The graphics card, by program: Windows counts it, in a library that is opened only when somebody looks. */
static struct {
    int tried;
    PDH_HQUERY query;
    PDH_HCOUNTER counter;
    PDH_STATUS(WINAPI *collect)(PDH_HQUERY);
    PDH_STATUS(WINAPI *values)(PDH_HCOUNTER, DWORD, LPDWORD, LPDWORD, PPDH_FMT_COUNTERVALUE_ITEM_W);
    void *room;
    DWORD size;
} card;

static void card_open(void) {
    card.tried = 1;
    HMODULE pdh = LoadLibraryExW(L"pdh.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!pdh) return;
    PDH_STATUS(WINAPI * open)(LPCWSTR, DWORD_PTR, PDH_HQUERY *) = (void *)GetProcAddress(pdh, "PdhOpenQueryW");
    PDH_STATUS(WINAPI * add)(PDH_HQUERY, LPCWSTR, DWORD_PTR, PDH_HCOUNTER *) = (void *)GetProcAddress(pdh, "PdhAddEnglishCounterW");
    card.collect = (void *)GetProcAddress(pdh, "PdhCollectQueryData");
    card.values = (void *)GetProcAddress(pdh, "PdhGetFormattedCounterArrayW");
    if (!open || !add || !card.collect || !card.values || open(NULL, 0, &card.query) != ERROR_SUCCESS) {
        card.query = NULL;
        return;
    }
    if (add(card.query, L"\\GPU Engine(*engtype_3D)\\Utilization Percentage", 0, &card.counter) != ERROR_SUCCESS) card.query = NULL;
}

/* How much of it each of these programs uses; its names are "pid_1234_luid_..._engtype_3D". */
static void card_read(Watch *out, const Found best[WATCH_KINDS]) {
    if (!card.tried) card_open();
    if (!card.query || card.collect(card.query) != ERROR_SUCCESS) return;
    DWORD size = card.size, count = 0;
    PDH_STATUS s = card.values(card.counter, PDH_FMT_DOUBLE, &size, &count, card.room);
    if (s == (PDH_STATUS)PDH_MORE_DATA) {
        void *room = realloc(card.room, size + 4096);
        if (!room) return;
        card.room = room;
        card.size = size += 4096;
        s = card.values(card.counter, PDH_FMT_DOUBLE, &size, &count, card.room);
    }
    if (s != ERROR_SUCCESS) return;
    const PDH_FMT_COUNTERVALUE_ITEM_W *all = card.room;
    double sum[WATCH_KINDS] = {0};
    for (DWORD i = 0; i < count; i++) {
        if (wcsncmp(all[i].szName, L"pid_", 4) != 0) continue;
        uint64_t id = wcstoul(all[i].szName + 4, NULL, 10);
        for (int k = 0; k < WATCH_KINDS; k++)
            if (best[k].id == id) sum[k] += all[i].FmtValue.doubleValue;
    }
    for (int k = 0; k < WATCH_KINDS; k++)
        if (out->each[k].there) out->each[k].gpu = sum[k] > 100 ? 100 : sum[k];
}

/* Is this Java the game's? The launcher keeps the ones it uses in folders of its own. */
static int is_game_java(HANDLE p) {
    WCHAR path[1024];
    DWORD n = 1024;
    if (!QueryFullProcessImageNameW(p, 0, path, &n)) return 0;
    CharLowerBuffW(path, n);
    return wcsstr(path, L"\\runtime\\") && (wcsstr(path, L"minecraft") || wcsstr(path, L"java-runtime") || wcsstr(path, L"jre-legacy") || wcsstr(path, L"4297127d64ec6"));
}

/* A Java of somebody's own plays the game if its window is the game's. */
static BOOL CALLBACK game_window(HWND w, LPARAM to) {
    WCHAR title[32];
    DWORD id = 0;
    if (!IsWindowVisible(w) || GetWindowTextW(w, title, 32) < 9 || wcsncmp(title, L"Minecraft", 9) != 0) return TRUE;
    GetWindowThreadProcessId(w, &id);
    DWORD *ids = (DWORD *)to;
    for (int i = 0; i < 8; i++)
        if (!ids[i]) {
            ids[i] = id;
            break;
        }
    return TRUE;
}

static int look(DWORD id, int threads, FILETIME now, int only_game_java, const DWORD windows[8], Found *f) {
    HANDLE p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, FALSE, id);
    if (!p) p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, id);
    if (!p) return 0;
    int right = 1;
    if (only_game_java) {
        right = is_game_java(p);
        for (int i = 0; i < 8 && windows[i]; i++) right |= windows[i] == id;
    }
    FILETIME made, ended, kernel, user;
    Counters m = {0};
    m.old.cb = sizeof(m);
    IO_COUNTERS io = {0};
    if (right && GetProcessTimes(p, &made, &ended, &kernel, &user)) {
        /* what is its own and in memory, as the Task Manager says it; before Windows 10 22H2, what it asked for */
        if (GetProcessMemoryInfo(p, (PROCESS_MEMORY_COUNTERS *)&m, sizeof(m))) {
            f->memory = m.private_here ? m.private_here : m.old.PrivateUsage;
        } else {
            PROCESS_MEMORY_COUNTERS_EX old = {0};
            old.cb = sizeof(old);
            if (GetProcessMemoryInfo(p, (PROCESS_MEMORY_COUNTERS *)&old, sizeof(old))) f->memory = old.PrivateUsage;
        }
        GetProcessIoCounters(p, &io);
        f->id = id;
        f->cpu = whole(kernel) + whole(user);
        f->reads = io.ReadTransferCount;
        f->writes = io.WriteTransferCount;
        f->open_for = (double)(whole(now) - whole(made)) / 1e7;
        f->threads = threads;
    } else {
        right = 0;
    }
    CloseHandle(p);
    return right;
}

int watch_read(Watch *out) {
    memset(out, 0, sizeof(*out));
    SYSTEM_INFO info;
    GetNativeSystemInfo(&info);
    out->cores = (int)info.dwNumberOfProcessors;
    FILETIME idle, kernel, user, now;
    if (!GetSystemTimes(&idle, &kernel, &user)) return 0;
    uint64_t all = whole(kernel) + whole(user); /* what is idle counts as the kernel's */
    whole_cpu(out, all - whole(idle), all);
    MEMORYSTATUSEX m = {sizeof(m)};
    if (GlobalMemoryStatusEx(&m)) out->memory = m.ullTotalPhys, out->memory_used = m.ullTotalPhys - m.ullAvailPhys;
    GetSystemTimeAsFileTime(&now);

    Found best[WATCH_KINDS] = {0};
    DWORD windows[8] = {0};
    EnumWindows(game_window, (LPARAM)windows);
    HANDLE list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if (list != INVALID_HANDLE_VALUE) {
        PROCESSENTRY32W e = {sizeof(e)};
        for (BOOL more = Process32FirstW(list, &e); more; more = Process32NextW(list, &e)) {
            int java = lstrcmpiW(e.szExeFile, L"javaw.exe") == 0 || lstrcmpiW(e.szExeFile, L"java.exe") == 0;
            int bedrock = lstrcmpiW(e.szExeFile, L"Minecraft.Windows.exe") == 0;
            int own = e.th32ProcessID == GetCurrentProcessId();
            if (!java && !bedrock && !own) continue;
            Found f = {0};
            if (look(e.th32ProcessID, (int)e.cntThreads, now, java, windows, &f)) keep(best, own ? WATCH_KEBITX : java ? WATCH_JAVA : WATCH_BEDROCK, &f);
        }
        CloseHandle(list);
    }
    compare(out, best, (double)GetTickCount64() / 1000);
    card_read(out, best);
    return 1;
}

#elif defined(__linux__)
/* ---------- Linux and Android ---------- */
#include <ctype.h>
#include <dirent.h>
#include <time.h>
#include <unistd.h>

static double clock_now(void) {
    struct timespec t;
    clock_gettime(CLOCK_BOOTTIME, &t);
    return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

/* The start of a small file, as text. */
static int text_of(const char *path, char *to, size_t room) {
    FILE *f = fopen(path, "rb");
    if (!f) return 0;
    size_t n = fread(to, 1, room - 1, f);
    fclose(f);
    to[n] = '\0';
    return n > 0 ? (int)n : 0;
}

static uint64_t after_word(const char *text, const char *word) {
    const char *p = strstr(text, word);
    return p ? strtoull(p + strlen(word), NULL, 10) : 0;
}

static int look(const char *id, double now, Found *f) {
    char path[64], text[1024];
    snprintf(path, sizeof(path), "/proc/%s/stat", id);
    if (!text_of(path, text, sizeof(text))) return 0;
    const char *p = strrchr(text, ')'); /* its name may have anything in it */
    if (!p) return 0;
    uint64_t v[24] = {0};
    int n = 0;
    for (p += 4; n < 24 && *p; n++) { /* from the fourth field */
        char *end;
        v[n] = (uint64_t)strtoll(p, &end, 10);
        if (end == p) break;
        p = end;
    }
    if (n < 19) return 0;
    double tick = (double)sysconf(_SC_CLK_TCK);
    f->id = strcmp(id, "self") == 0 ? (uint64_t)getpid() : strtoull(id, NULL, 10);
    f->cpu = (uint64_t)((double)(v[10] + v[11]) / tick * 1e7);
    f->threads = (int)v[16];
    f->open_for = now - (double)v[18] / tick;
    snprintf(path, sizeof(path), "/proc/%s/statm", id);
    if (text_of(path, text, sizeof(text))) {
        unsigned long long all, here, shared;
        if (sscanf(text, "%llu %llu %llu", &all, &here, &shared) == 3 && here >= shared) f->memory = (here - shared) * (uint64_t)sysconf(_SC_PAGESIZE);
    }
    snprintf(path, sizeof(path), "/proc/%s/io", id); /* only of one's own programs */
    if (text_of(path, text, sizeof(text))) f->reads = after_word(text, "\nread_bytes: "), f->writes = after_word(text, "\nwrite_bytes: ");
    return 1;
}

int watch_read(Watch *out) {
    memset(out, 0, sizeof(*out));
    double now = clock_now();
    char text[4096];
    out->cores = (int)sysconf(_SC_NPROCESSORS_ONLN);
    out->cpu = -1;
    if (text_of("/proc/stat", text, sizeof(text)) && strncmp(text, "cpu ", 4) == 0) { /* Android does not say */
        uint64_t all = 0, idle = 0;
        const char *p = text + 4;
        for (int i = 0; i < 8; i++) {
            char *end;
            uint64_t v = strtoull(p, &end, 10);
            p = end;
            all += v;
            if (i == 3 || i == 4) idle += v;
        }
        whole_cpu(out, all - idle, all);
    }
    if (text_of("/proc/meminfo", text, sizeof(text))) {
        out->memory = after_word(text, "MemTotal:") * 1024;
        uint64_t free_now = after_word(text, "MemAvailable:") * 1024;
        out->memory_used = out->memory > free_now ? out->memory - free_now : 0;
    }
    Found best[WATCH_KINDS] = {0};
    look("self", now, &best[WATCH_KEBITX]);
    DIR *dir = opendir("/proc");
    for (struct dirent *e; dir && (e = readdir(dir)) != NULL;) {
        if (!isdigit((unsigned char)e->d_name[0])) continue;
        char path[300];
        snprintf(path, sizeof(path), "/proc/%s/cmdline", e->d_name);
        int n = text_of(path, text, sizeof(text));
        if (!n) continue;
        for (int i = 0; i < n; i++)
            if (!text[i]) text[i] = ' ';
        /* Bedrock on Linux is the phones' game or a server, and Java's is told by its main class */
        const char *end = strchr(text, ' '), *name = text;
        for (const char *q = text; *q && q != end; q++)
            if (*q == '/') name = q + 1;
        WatchKind kind;
        if (strncmp(name, "bedrock_server", 14) == 0 || strncmp(name, "mcpelauncher-cl", 15) == 0 || strstr(text, "com.mojang.minecraftpe")) kind = WATCH_BEDROCK;
        else if (strncmp(name, "java", 4) == 0 && (strstr(text, "net.minecraft") || strstr(text, "/.minecraft/"))) kind = WATCH_JAVA;
        else continue;
        Found f = {0};
        if (look(e->d_name, now, &f)) keep(best, kind, &f);
    }
    if (dir) closedir(dir);
    compare(out, best, now);
    return 1;
}

#elif defined(__APPLE__)
/* ---------- macOS ---------- */
#include <libproc.h>
#include <mach/mach.h>
#include <mach/mach_time.h>
#include <sys/sysctl.h>
#include <time.h>
#include <unistd.h>

static int look(pid_t id, double now, Found *f) {
    struct rusage_info_v2 u;
    struct proc_taskinfo t;
    struct proc_bsdinfo b;
    if (proc_pid_rusage(id, RUSAGE_INFO_V2, (rusage_info_t *)&u) != 0) return 0;
    mach_timebase_info_data_t unit = {0};
    mach_timebase_info(&unit);
    f->id = (uint64_t)id;
    f->cpu = (u.ri_user_time + u.ri_system_time) * unit.numer / unit.denom / 100;
    f->memory = u.ri_phys_footprint;
    f->reads = u.ri_diskio_bytesread;
    f->writes = u.ri_diskio_byteswritten;
    if (proc_pidinfo(id, PROC_PIDTASKINFO, 0, &t, sizeof(t)) == sizeof(t)) f->threads = t.pti_threadnum;
    if (proc_pidinfo(id, PROC_PIDTBSDINFO, 0, &b, sizeof(b)) == sizeof(b)) f->open_for = now - (double)b.pbi_start_tvsec;
    return 1;
}

int watch_read(Watch *out) {
    memset(out, 0, sizeof(*out));
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    double now = (double)t.tv_sec + (double)t.tv_nsec / 1e9;
    out->cores = (int)sysconf(_SC_NPROCESSORS_ONLN);
    mach_port_t host = mach_host_self();
    host_cpu_load_info_data_t cpu;
    mach_msg_type_number_t n = HOST_CPU_LOAD_INFO_COUNT;
    if (host_statistics64(host, HOST_CPU_LOAD_INFO, (host_info64_t)&cpu, &n) == KERN_SUCCESS) {
        uint64_t idle = cpu.cpu_ticks[CPU_STATE_IDLE], busy = (uint64_t)cpu.cpu_ticks[CPU_STATE_USER] + cpu.cpu_ticks[CPU_STATE_SYSTEM] + cpu.cpu_ticks[CPU_STATE_NICE];
        whole_cpu(out, busy, busy + idle);
    }
    vm_statistics64_data_t vm;
    n = HOST_VM_INFO64_COUNT;
    size_t size = sizeof(out->memory);
    sysctlbyname("hw.memsize", &out->memory, &size, NULL, 0);
    if (host_statistics64(host, HOST_VM_INFO64, (host_info64_t)&vm, &n) == KERN_SUCCESS) out->memory_used = ((uint64_t)vm.internal_page_count + vm.wire_count + vm.compressor_page_count - vm.purgeable_count) * (uint64_t)getpagesize();
    Found best[WATCH_KINDS] = {0};
    look(getpid(), now, &best[WATCH_KEBITX]);
    static pid_t ids[8192];
    int count = proc_listallpids(ids, sizeof(ids));
    for (int i = 0; i < count; i++) {
        char path[PROC_PIDPATHINFO_MAXSIZE];
        if (proc_pidpath(ids[i], path, sizeof(path)) <= 0) continue;
        const char *name = strrchr(path, '/');
        /* the launcher keeps the Java it uses in a folder of its own; Bedrock is not for Mac */
        if (!name || strncmp(name, "/java", 5) != 0 || (!strstr(path, "minecraft") && !strstr(path, "java-runtime"))) continue;
        Found f = {0};
        if (look(ids[i], now, &f)) keep(best, WATCH_JAVA, &f);
    }
    compare(out, best, now);
    return 1;
}

#else
int watch_read(Watch *out) {
    memset(out, 0, sizeof(*out));
    Found best[WATCH_KINDS] = {0};
    compare(out, best, 0);
    whole_cpu(out, 0, 0);
    return 0;
}
#endif

void watch_rest(void) { memset(&last, 0, sizeof(last)); }
