/* The shared window (ui.c) with no screen, on any system: it opens what it is given, does the steps
 * and saves the picture. For tests, and to see on one system what another will show.
 *
 *   kebitx-headless <engine library> <font> <bold font> out.bmp [path] [--steps spau] [--with other]
 *                   [--touch] [--area 0,60,1080,2000]
 *                   [--lang es] [--theme light] [--size 1224x801] [--click x,y]... [--scale 1.5]
 *
 * The steps are those of win32.c, and: C and B ask as the buttons do, y says yes, f chooses a folder,
 * l the language. Clicks come after the steps. It reads no settings and leaves none. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "draw.h"
#include "ui.h"
#include "watch.h"

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
static HMODULE library;
static void *symbol(const char *name) { return (void *)GetProcAddress(library, name); }
static int open_library(const char *path) { return (library = LoadLibraryA(path)) ? 0 : -1; }
static int list(const char *folder, void (*each)(void *, const char *, int), void *to) {
    char pattern[MAX_PATH];
    WIN32_FIND_DATAA found;
    if ((size_t)snprintf(pattern, sizeof(pattern), "%s/*", folder) >= sizeof(pattern)) return -1;
    HANDLE h = FindFirstFileA(pattern, &found);
    if (h == INVALID_HANDLE_VALUE) return -1;
    do {
        if (each && strcmp(found.cFileName, ".") != 0 && strcmp(found.cFileName, "..") != 0) each(to, found.cFileName, (found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0);
    } while (FindNextFileA(h, &found));
    FindClose(h);
    return 0;
}
#else
#include <dirent.h>
#include <dlfcn.h>
#include <sys/stat.h>
static void *library;
static void *symbol(const char *name) { return dlsym(library, name); }
static int open_library(const char *path) { return (library = dlopen(path, RTLD_NOW)) ? 0 : -1; }
static int list(const char *folder, void (*each)(void *, const char *, int), void *to) {
    DIR *d = opendir(folder);
    if (!d) return -1;
    for (struct dirent *e; each && (e = readdir(d));) {
        char full[8192];
        struct stat st;
        if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
        snprintf(full, sizeof(full), "%s/%s", folder, e->d_name);
        if (stat(full, &st) == 0) each(to, e->d_name, S_ISDIR(st.st_mode));
    }
    closedir(d);
    return 0;
}
#endif

/* With no window there is no one to wait for: the work is done at once, and its notes after it. */
static void *notes[65536];
static size_t note_count;
static int start(void (*work)(void *), void *arg) {
    work(arg);
    return 0;
}
static void post(void *note) {
    if (note_count < sizeof(notes) / sizeof(notes[0])) notes[note_count++] = note;
    else abort();
}
static void settle(void) {
    for (size_t i = 0; i < note_count; i++) ui_note(notes[i]);
    note_count = 0;
}
static void show(const char *folder) { printf("show %s\n", folder); }
static void copy(const char *text) { printf("copy %zu bytes\n", strlen(text)); }
static void paste(void) {}
static int make_folder(const char *folder) {
    (void)folder;
    return -1;
}

/* The same on every computer: a game that is opened after a while, and an app that does little. */
static int watch(Watch *w) {
    static int at;
    int i = at++ % 121, open = i > 30, wave = (i * 7) % 11, load = i > 90 && i < 100 ? 30 : 0;
    *w = (Watch){.cpu = 12 + wave + (open ? 28 + load : 0), .cores = 12, .memory = 16ull << 30, .memory_used = (6ull << 30) + (open ? (uint64_t)(i < 60 ? i - 30 : 30) * 110 << 20 : 0)};
    w->each[WATCH_KEBITX] = (WatchOne){1, wave / 10.0, 0, 46ull << 20, 0, 0, 300 + i, 9};
    if (open) w->each[WATCH_JAVA] = (WatchOne){1, 24 + wave / 2.0 + load, 61, (uint64_t)(i < 60 ? i - 20 : 40) * 90 << 20, 3 << 20, 1 << 20, i - 30, 88};
    return 1;
}

static int save(const char *path, const uint32_t *pixels, int w, int h) {
    size_t count = (size_t)w * (size_t)h, i = 1;
    while (i < count && pixels[i] == pixels[0]) i++;
    if (i == count) return -1; /* one colour everywhere: nothing was drawn */
    uint32_t size = (uint32_t)(count * 4), total = 54 + size, off = 54, high = (uint32_t)-h, wide = (uint32_t)w;
    unsigned char head[54] = {'B', 'M'};
    memcpy(head + 2, &total, 4);
    memcpy(head + 10, &off, 4);
    head[14] = 40;
    memcpy(head + 18, &wide, 4);
    memcpy(head + 22, &high, 4);
    head[26] = 1;
    head[28] = 32;
    FILE *f = fopen(path, "wb");
    if (!f) return -1;
    int ok = fwrite(head, 54, 1, f) == 1 && fwrite(pixels, size, 1, f) == 1;
    return fclose(f) == 0 && ok ? 0 : -1;
}

int main(int argc, char **argv) {
    if (argc < 5) {
        fprintf(stderr, "usage: kebitx-headless <engine> <font> <bold font> out.bmp [path] [--steps ...]\n");
        return 2;
    }
    const char *path = NULL, *steps = "", *with = NULL, *language = "en", *theme = NULL;
    int w = 1224, h = 801, clicks[64][2], click_count = 0, touch = 0, area[4] = {0};
    float scale = 1;
    for (int i = 5; i < argc; i++) {
        const char *next = i + 1 < argc ? argv[i + 1] : "";
        if (strcmp(argv[i], "--steps") == 0) steps = next, i++;
        else if (strcmp(argv[i], "--with") == 0) with = next, i++;
        else if (strcmp(argv[i], "--lang") == 0) language = next, i++;
        else if (strcmp(argv[i], "--theme") == 0) theme = next, i++;
        else if (strcmp(argv[i], "--scale") == 0) scale = (float)atof(next), i++;
        else if (strcmp(argv[i], "--touch") == 0) touch = 1;
        else if (strcmp(argv[i], "--area") == 0 && sscanf(next, "%d,%d,%d,%d", &area[0], &area[1], &area[2], &area[3]) == 4) i++;
        else if (strcmp(argv[i], "--size") == 0 && sscanf(next, "%dx%d", &w, &h) == 2) i++;
        else if (strcmp(argv[i], "--click") == 0 && click_count < 64 && sscanf(next, "%d,%d", &clicks[click_count][0], &clicks[click_count][1]) == 2) click_count++, i++;
        else path = argv[i];
    }
    if (w < 320 || h < 240 || w > 8192 || h > 8192) return 2;
    if (open_library(argv[1]) != 0) return 3;
    if (font_add(FACE_REGULAR, argv[2]) != 0) return 4;
    font_add(FACE_BOLD, argv[3]);
    const System system = {symbol, start, post, list, show, copy, paste, ".", NULL, make_folder, touch, .watch = watch};
    if (ui_start(&system, language, scale) != 0) return 3;
    ui_force(language, theme);
    ui_area(area[0], area[1], area[2], area[3]);
    uint32_t *pixels = malloc((size_t)w * (size_t)h * 4);
    if (!pixels) return 1;
    ui_draw(pixels, w, h);
    ui_open(path);
    settle();
    for (const char *s = steps; *s; s++) {
        ui_draw(pixels, w, h);
        ui_step(*s, with);
        settle();
    }
    for (int i = 0; i < click_count; i++) {
        ui_draw(pixels, w, h);
        uint32_t time = (uint32_t)(i + 1) * 100;
        if (touch) {
            ui_finger(clicks[i][0], clicks[i][1], time, FINGER_DOWN);
            ui_finger(clicks[i][0], clicks[i][1], time, FINGER_UP);
        } else {
            ui_mouse_move(clicks[i][0], clicks[i][1]);
            ui_mouse_down(clicks[i][0], clicks[i][1], time);
        }
        settle();
    }
    ui_draw(pixels, w, h);
    while (ui_loading()) ui_tick();
    ui_draw(pixels, w, h);
    int saved = save(argv[4], pixels, w, h);
    free(pixels);
    return saved == 0 ? 0 : 5;
}
