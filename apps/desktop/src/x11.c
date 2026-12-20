/* kebitx's desktop app on Linux, in C with no library at all but libc: it speaks
 * the X11 protocol over the server's socket, so neither libX11 nor its headers are
 * needed to build it or to run it. It works under Wayland too, through XWayland.
 * The engine is libkebitx_ffi.so, next to the executable.
 *
 * What the window shows is in ui.c, drawn into memory with draw.c, text included:
 * here it is put on the screen, and what people do is passed on.
 *
 *   kebitx-app [path]
 *
 * For tests, with no one at the screen (under Xvfb, for one):
 *
 *   kebitx-app [path] --steps sp --capture out.bmp
 *
 * as on Windows: see win32.c. The capture is what the server has on the window, and it
 * fails if that is not what was drawn.
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include "draw.h"
#include "ui.h"
#include "watch.h"

typedef uint8_t u8;
typedef uint16_t u16;
typedef uint32_t u32;

static struct {
    int fd;
    u8 out[65536];
    size_t out_len;
    u16 seq;
    u32 next_id, id_base, id_mask;
    u32 root, visual;
    u8 depth, min_keycode, max_keycode;
    int screen_w, screen_h;
    u32 *keysyms;
    int syms_per_code, code_count;
    u8 queue[256][32]; /* events that came while waiting for an answer */
    unsigned queue_head, queue_len;

    u32 window, gc, time;
    u32 atom_protocols, atom_delete, atom_utf8, atom_clipboard, atom_targets, atom_paste;
    u32 atom_position, atom_status, atom_drop, atom_finished, atom_drop_selection, atom_action_copy, atom_uris;
    u32 dragger; /* the window something was dropped from */
    char *copied;

    int w, h, drawn_w, drawn_h, exposed;
    u32 *pixels, *shown; /* the picture, and the one the server has */

    void *engine;
    int notes[2]; /* the pipe from the engine's thread */
    const char *capture_to, *steps, *with;
    int exit_code, running;
} app;

/* ---------- the connection ---------- */

static void flush_out(void) {
    size_t at = 0;
    while (at < app.out_len) {
        ssize_t n = write(app.fd, app.out + at, app.out_len - at);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) {
            fprintf(stderr, "kebitx-app: the X server went away\n");
            exit(4);
        }
        at += (size_t)n;
    }
    app.out_len = 0;
}

static void put(const void *data, size_t n) {
    const u8 *from = data;
    while (n) {
        if (app.out_len == sizeof(app.out)) flush_out();
        size_t room = sizeof(app.out) - app.out_len, take = n < room ? n : room;
        memcpy(app.out + app.out_len, from, take);
        app.out_len += take;
        from += take;
        n -= take;
    }
}

static void put8(u8 v) { put(&v, 1); }
static void put16(u16 v) { put(&v, 2); }
static void put32(u32 v) { put(&v, 4); }
static void put_i16(int v) { put16((u16)(int16_t)v); }

static void pad4(size_t n) {
    static const u8 zero[4] = {0};
    put(zero, (4 - (n % 4)) % 4);
}

/* Every request starts so; `words` is its whole length in 4-byte units. */
static void request(u8 opcode, u8 data, u16 words) {
    put8(opcode);
    put8(data);
    put16(words);
    app.seq++;
}

static void read_all(void *to, size_t n) {
    u8 *p = to;
    while (n) {
        ssize_t got = read(app.fd, p, n);
        if (got < 0 && errno == EINTR) continue;
        if (got <= 0) {
            fprintf(stderr, "kebitx-app: the X server went away\n");
            exit(4);
        }
        p += got;
        n -= (size_t)got;
    }
}

static u16 get16(const u8 *p) {
    u16 v;
    memcpy(&v, p, 2);
    return v;
}

static u32 get32(const u8 *p) {
    u32 v;
    memcpy(&v, p, 4);
    return v;
}

static void say_error(const u8 *e) {
    fprintf(stderr, "kebitx-app: X error %u on request %u (sequence %u)\n", (unsigned)e[1], (unsigned)e[10],
            (unsigned)get16(e + 2));
}

/* The answer to the last request: its first 32 bytes, and what follows them in new
 * memory (to free). Events that arrive first wait in the queue. NULL extra and
 * return 0 when the server refused it. */
static int wait_reply(u8 head[32], u8 **extra, size_t *extra_len) {
    flush_out();
    if (extra) *extra = NULL;
    if (extra_len) *extra_len = 0;
    for (;;) {
        u8 m[32];
        read_all(m, 32);
        if (m[0] == 1) {
            size_t more = (size_t)get32(m + 4) * 4;
            u8 *body = more ? malloc(more) : NULL;
            if (more && !body) exit(4);
            if (more) read_all(body, more);
            if (get16(m + 2) != app.seq) {
                free(body); /* an answer nobody waits for */
                continue;
            }
            memcpy(head, m, 32);
            if (extra) {
                *extra = body;
                if (extra_len) *extra_len = more;
            } else {
                free(body);
            }
            return 1;
        }
        if (m[0] == 0) {
            if (get16(m + 2) == app.seq) return 0;
            say_error(m);
            continue;
        }
        if (app.queue_len < 256) {
            memcpy(app.queue[(app.queue_head + app.queue_len) % 256], m, 32);
            app.queue_len++;
        }
    }
}

/* ---------- connecting ---------- */

static int open_socket(const char *display, int *number) {
    const char *colon = display ? strrchr(display, ':') : NULL;
    if (!colon) return -1;
    *number = atoi(colon + 1);
    size_t host_len = (size_t)(colon - display);
    if (host_len == 0 || (host_len == 4 && memcmp(display, "unix", 4) == 0)) {
        struct sockaddr_un addr;
        memset(&addr, 0, sizeof(addr));
        addr.sun_family = AF_UNIX;
        snprintf(addr.sun_path, sizeof(addr.sun_path), "/tmp/.X11-unix/X%d", *number);
        int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
        if (fd >= 0 && connect(fd, (struct sockaddr *)&addr, sizeof(addr)) == 0) return fd;
        if (fd >= 0) close(fd);
        return -1;
    }
    char host[256], port[16];
    if (host_len >= sizeof(host)) return -1;
    memcpy(host, display, host_len);
    host[host_len] = '\0';
    snprintf(port, sizeof(port), "%d", 6000 + *number);
    struct addrinfo hints, *found = NULL;
    memset(&hints, 0, sizeof(hints));
    hints.ai_socktype = SOCK_STREAM;
    if (getaddrinfo(host, port, &hints, &found) != 0) return -1;
    int fd = -1;
    for (struct addrinfo *a = found; a; a = a->ai_next) {
        fd = socket(a->ai_family, a->ai_socktype | SOCK_CLOEXEC, a->ai_protocol);
        if (fd >= 0 && connect(fd, a->ai_addr, a->ai_addrlen) == 0) break;
        if (fd >= 0) close(fd);
        fd = -1;
    }
    freeaddrinfo(found);
    return fd;
}

/* The MIT-MAGIC-COOKIE-1 for this display in ~/.Xauthority, if there is one. Fields
 * there are big-endian: a family, then address, number, name and data, each with
 * its length. An entry with no number fits any display. */
static size_t find_cookie(int number, u8 cookie[16]) {
    char path[4096];
    const char *file = getenv("XAUTHORITY");
    const char *home = getenv("HOME");
    if (file) snprintf(path, sizeof(path), "%s", file);
    else if (home) snprintf(path, sizeof(path), "%s/.Xauthority", home);
    else return 0;
    FILE *f = fopen(path, "rb");
    if (!f) return 0;
    char wanted[16];
    snprintf(wanted, sizeof(wanted), "%d", number);
    size_t found = 0;
    for (;;) {
        u8 family[2];
        if (fread(family, 1, 2, f) != 2) break;
        char fields[4][256];
        size_t lens[4];
        int ok = 1;
        for (int i = 0; i < 4 && ok; i++) {
            u8 len[2];
            if (fread(len, 1, 2, f) != 2) {
                ok = 0;
                break;
            }
            lens[i] = ((size_t)len[0] << 8) | len[1];
            size_t keep = lens[i] < 256 ? lens[i] : 256;
            if (fread(fields[i], 1, keep, f) != keep) ok = 0;
            if (lens[i] > keep && fseek(f, (long)(lens[i] - keep), SEEK_CUR) != 0) ok = 0;
        }
        if (!ok) break;
        int fits = lens[1] == 0 || (lens[1] == strlen(wanted) && memcmp(fields[1], wanted, lens[1]) == 0);
        if (fits && lens[2] == 18 && memcmp(fields[2], "MIT-MAGIC-COOKIE-1", 18) == 0 && lens[3] == 16) {
            memcpy(cookie, fields[3], 16);
            found = 16;
            if (lens[1] != 0) break; /* one for this very display: the best there is */
        }
    }
    fclose(f);
    return found;
}

static int connect_server(void) {
    int number = 0;
    app.fd = open_socket(getenv("DISPLAY"), &number);
    if (app.fd < 0) return -1;

    u8 cookie[16];
    size_t cookie_len = find_cookie(number, cookie);
    static const char auth_name[] = "MIT-MAGIC-COOKIE-1";
    size_t name_len = cookie_len ? 18 : 0;
    put8('l'); /* this client's byte order, little-endian: the server follows it */
    put8(0);
    put16(11);
    put16(0);
    put16((u16)name_len);
    put16((u16)cookie_len);
    put16(0);
    put(auth_name, name_len);
    pad4(name_len);
    put(cookie, cookie_len);
    pad4(cookie_len);
    flush_out();

    u8 head[8];
    read_all(head, 8);
    size_t more = (size_t)get16(head + 6) * 4;
    u8 *body = malloc(more ? more : 1);
    if (!body) return -1;
    read_all(body, more);
    if (head[0] != 1) {
        fprintf(stderr, "kebitx-app: the X server refused the connection: %.*s\n", (int)head[1], (char *)body);
        free(body);
        return -1;
    }
    if (more < 32) {
        free(body);
        return -1;
    }
    app.id_base = get32(body + 4);
    app.id_mask = get32(body + 8);
    u16 vendor_len = get16(body + 16);
    u8 format_count = body[21];
    app.min_keycode = body[26];
    app.max_keycode = body[27];
    size_t screen_at = 32 + (((size_t)vendor_len + 3) & ~(size_t)3) + (size_t)format_count * 8;
    if (screen_at + 40 > more || body[20] == 0) {
        free(body);
        return -1;
    }
    const u8 *screen = body + screen_at;
    app.root = get32(screen);
    app.screen_w = get16(screen + 20);
    app.screen_h = get16(screen + 22);
    app.visual = get32(screen + 32);
    app.depth = screen[38];
    /* pixels of 0xRRGGBB, as every desktop today */
    if (app.depth != 24 && app.depth != 32) {
        fprintf(stderr, "kebitx-app: a screen of depth %u is not supported\n", (unsigned)app.depth);
        free(body);
        return -1;
    }
    free(body);
    return 0;
}

static u32 new_id(void) {
    /* ids are the base with bits only where the mask allows: count in those */
    u32 mask = app.id_mask;
    u32 low = mask & (~mask + 1);
    u32 id = app.id_base | ((++app.next_id * low) & mask);
    return id;
}

static u32 intern(const char *name) {
    size_t n = strlen(name);
    request(16, 0, (u16)(2 + (n + 3) / 4));
    put16((u16)n);
    put16(0);
    put(name, n);
    pad4(n);
    u8 reply[32];
    return wait_reply(reply, NULL, NULL) ? get32(reply + 8) : 0;
}

/* ---------- fonts: this system's, whichever it has ---------- */

/* The ones that read best first. What matters is that one is found. */
static const char *const regular_names[] = {"NotoSans-Regular.ttf", "NotoSans[wght].ttf", "NotoSans[wdth,wght].ttf", "AdwaitaSans-Regular.ttf", "Ubuntu-R.ttf", "Ubuntu[wdth,wght].ttf",
                                            "Roboto-Regular.ttf", "OpenSans-Regular.ttf", "DejaVuSans.ttf", "LiberationSans-Regular.ttf", "Arimo-Regular.ttf", "FreeSans.ttf", NULL};
static const char *const bold_names[] = {"NotoSans-Bold.ttf", "Ubuntu-B.ttf", "Roboto-Bold.ttf", "OpenSans-Bold.ttf", "DejaVuSans-Bold.ttf", "LiberationSans-Bold.ttf", "Arimo-Bold.ttf", "FreeSansBold.ttf", NULL};
/* for the characters those do not have */
static const char *const wide_names[] = {"NotoSansSC-Regular.ttf", "NotoSansSC[wght].ttf", "NotoSansCJK-Regular.ttc", "NotoSansCJKsc-Regular.otf", "SourceHanSansSC-Regular.otf", "wqy-microhei.ttc", "wqy-zenhei.ttc", "DroidSansFallbackFull.ttf", "DroidSansFallback.ttf", NULL};

typedef struct {
    char *regular[16], *bold[16], *wide[16], *any;
} FontsFound;

static void keep_font(char **found, const char *const *names, const char *name, const char *path) {
    for (int i = 0; names[i] && i < 16; i++)
        if (!found[i] && strcmp(names[i], name) == 0) found[i] = strdup(path);
}

static void look_for_fonts(const char *folder, FontsFound *found, int depth) {
    DIR *d = depth < 8 ? opendir(folder) : NULL;
    if (!d) return;
    for (struct dirent *e; (e = readdir(d));) {
        char path[4096];
        if (e->d_name[0] == '.' || (size_t)snprintf(path, sizeof(path), "%s/%s", folder, e->d_name) >= sizeof(path)) continue;
        struct stat st;
        if (stat(path, &st) != 0) continue;
        if (S_ISDIR(st.st_mode)) {
            look_for_fonts(path, found, depth + 1);
            continue;
        }
        size_t n = strlen(e->d_name);
        if (n < 5 || (strcasecmp(e->d_name + n - 4, ".ttf") != 0 && strcasecmp(e->d_name + n - 4, ".otf") != 0 && strcasecmp(e->d_name + n - 4, ".ttc") != 0)) continue;
        keep_font(found->regular, regular_names, e->d_name, path);
        keep_font(found->bold, bold_names, e->d_name, path);
        keep_font(found->wide, wide_names, e->d_name, path);
        if (!found->any) found->any = strdup(path);
    }
    closedir(d);
}

static int load_fonts(void) {
    FontsFound found = {0};
    const char *named = getenv("KEBITX_FONT"), *home = getenv("HOME");
    int regular = named && font_add(FACE_REGULAR, named) == 0;
    char mine[4096];
    look_for_fonts("/usr/share/fonts", &found, 0);
    look_for_fonts("/usr/local/share/fonts", &found, 0);
    look_for_fonts("/run/current-system/sw/share/X11/fonts", &found, 0);
    if (home && (size_t)snprintf(mine, sizeof(mine), "%s/.local/share/fonts", home) < sizeof(mine)) look_for_fonts(mine, &found, 0);
    if (home && (size_t)snprintf(mine, sizeof(mine), "%s/.fonts", home) < sizeof(mine)) look_for_fonts(mine, &found, 0);
    int bold = 0, wide = 0;
    for (int i = 0; i < 16; i++) {
        if (!regular && found.regular[i]) regular = font_add(FACE_REGULAR, found.regular[i]) == 0;
    }
    if (!regular && found.any) regular = font_add(FACE_REGULAR, found.any) == 0;
    for (int i = 0; i < 16; i++) {
        if (!bold && found.bold[i]) bold = font_add(FACE_BOLD, found.bold[i]) == 0;
        if (!wide && found.wide[i]) wide = font_add(FACE_REGULAR, found.wide[i]) == 0;
        free(found.regular[i]);
        free(found.bold[i]);
        free(found.wide[i]);
    }
    free(found.any);
    return regular ? 0 : -1;
}

/* ---------- what the window asks of this system ---------- */

static void *symbol(const char *name) { return app.engine ? dlsym(app.engine, name) : NULL; }

typedef struct {
    void (*work)(void *);
    void *arg;
} Task;

static void *run_task(void *arg) {
    Task task = *(Task *)arg;
    free(arg);
    task.work(task.arg);
    return NULL;
}

static int start(void (*work)(void *), void *arg) {
    Task *task = malloc(sizeof(Task));
    if (!task) return -1;
    *task = (Task){work, arg};
    pthread_t thread;
    if (pthread_create(&thread, NULL, run_task, task) != 0) {
        free(task);
        return -1;
    }
    pthread_detach(thread);
    return 0;
}

static void post(void *note) {
    ssize_t n;
    do {
        n = write(app.notes[1], &note, sizeof(note));
    } while (n < 0 && errno == EINTR);
}

static int list(const char *folder, void (*each)(void *, const char *, int), void *to) {
    DIR *d = opendir(folder);
    if (!d) return -1;
    for (struct dirent *e; each && (e = readdir(d));) {
        char full[8192];
        struct stat st;
        if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
        if ((size_t)snprintf(full, sizeof(full), "%s/%s", folder, e->d_name) >= sizeof(full)) continue;
        if (stat(full, &st) == 0) each(to, e->d_name, S_ISDIR(st.st_mode));
    }
    closedir(d);
    return 0;
}

/* In the file manager: a file, by the folder it is in. */
static void show(const char *path) {
    char folder[4096];
    struct stat st;
    snprintf(folder, sizeof(folder), "%s", path);
    if (stat(folder, &st) == 0 && !S_ISDIR(st.st_mode)) {
        char *slash = strrchr(folder, '/');
        if (slash && slash != folder) *slash = '\0';
    }
    pid_t child = fork();
    if (child == 0) {
        /* once more, so that nobody has to wait for it */
        if (fork() == 0) {
            execlp("xdg-open", "xdg-open", folder, (char *)NULL);
            _exit(127);
        }
        _exit(0);
    }
    if (child > 0) waitpid(child, NULL, 0);
}

static void ask_selection(u32 selection, u32 type, u32 time) {
    request(24, 0, 6); /* ConvertSelection */
    put32(app.window);
    put32(selection);
    put32(type);
    put32(app.atom_paste);
    put32(time);
}

static void copy(const char *text) {
    free(app.copied);
    app.copied = strdup(text);
    request(22, 0, 4); /* SetSelectionOwner */
    put32(app.window);
    put32(app.atom_clipboard);
    put32(app.time);
}

static void paste(void) { ask_selection(app.atom_clipboard, app.atom_utf8, app.time); }

static int make_folder(const char *folder) {
    char path[4096];
    if ((size_t)snprintf(path, sizeof(path), "%s", folder) >= sizeof(path)) return -1;
    for (char *p = path + 1; *p; p++) {
        if (*p != '/') continue;
        *p = '\0';
        mkdir(path, 0755);
        *p = '/';
    }
    return mkdir(path, 0755) == 0 || errno == EEXIST ? 0 : -1;
}

/* ---------- the picture, on the screen ---------- */

static void set_property(u32 name, u32 type, u8 format, const void *data, size_t count) {
    size_t bytes = count * format / 8;
    request(18, 0, (u16)(6 + (bytes + 3) / 4)); /* ChangeProperty */
    put32(app.window);
    put32(name);
    put32(type);
    put8(format);
    put8(0);
    put16(0);
    put32((u32)count);
    put(data, bytes);
    pad4(bytes);
}

/* Some rows of the picture, in as many requests as it takes: one has at most 256 KB. */
static void send_rows(int from, int to) {
    int most = (int)((65535u * 4 - 24) / ((size_t)app.w * 4));
    while (from < to) {
        int rows = to - from < most ? to - from : most;
        size_t bytes = (size_t)rows * (size_t)app.w * 4;
        request(72, 2, (u16)(6 + bytes / 4)); /* PutImage, as pixels */
        put32(app.window);
        put32(app.gc);
        put16((u16)app.w);
        put16((u16)rows);
        put_i16(0);
        put_i16(from);
        put8(0);
        put8(app.depth);
        put16(0);
        put(app.pixels + (size_t)from * (size_t)app.w, bytes);
        from += rows;
    }
}

/* Draws, and sends the rows that changed; all of them when the server may have lost them. */
static void present(int all) {
    size_t count = (size_t)app.w * (size_t)app.h;
    if (app.drawn_w != app.w || app.drawn_h != app.h) {
        free(app.pixels);
        free(app.shown);
        app.pixels = malloc(count * 4);
        app.shown = malloc(count * 4);
        if (!app.pixels || !app.shown) exit(4);
        app.drawn_w = app.w;
        app.drawn_h = app.h;
        all = 1;
    }
    ui_draw(app.pixels, app.w, app.h);
    size_t row = (size_t)app.w * 4;
    for (int y = 0; y < app.h;) {
        int end = y;
        while (end < app.h && (all || memcmp(app.pixels + (size_t)end * (size_t)app.w, app.shown + (size_t)end * (size_t)app.w, row) != 0)) end++;
        if (end > y) send_rows(y, end);
        y = end + 1;
    }
    memcpy(app.shown, app.pixels, count * 4);
}

/* What the server has on the window, saved as a picture: it has to be what was drawn. */
static int save_capture(const char *path) {
    present(1);
    request(73, 2, 5); /* GetImage, as pixels */
    put32(app.window);
    put_i16(0);
    put_i16(0);
    put16((u16)app.w);
    put16((u16)app.h);
    put32(0xFFFFFFFFu);
    u8 head[32];
    u8 *pixels = NULL;
    size_t size = 0, count = (size_t)app.w * (size_t)app.h, need = count * 4;
    if (!wait_reply(head, &pixels, &size) || !pixels || size < need) {
        free(pixels);
        return 3;
    }
    size_t unlike = 0, drawn = 0;
    for (size_t i = 0; i < count; i++) {
        unlike += (get32(pixels + i * 4) & 0xFFFFFFu) != (app.pixels[i] & 0xFFFFFFu);
        drawn += app.pixels[i] != app.pixels[0];
    }
    int result = !drawn ? 3 : unlike ? 6 : 0;
    if (unlike) fprintf(stderr, "kebitx-app: %zu pixels of the window are not the ones drawn\n", unlike);
    FILE *f = fopen(path, "wb");
    if (f) {
        u8 file[54] = {'B', 'M'};
        u32 total = (u32)(54 + need), off = 54, w = (u32)app.w, h = (u32)-app.h;
        memcpy(file + 2, &total, 4);
        memcpy(file + 10, &off, 4);
        file[14] = 40;
        memcpy(file + 18, &w, 4);
        memcpy(file + 22, &h, 4);
        file[26] = 1;
        file[28] = 32;
        if (fwrite(file, 54, 1, f) != 1 || fwrite(pixels, need, 1, f) != 1) result = 3;
        if (fclose(f) != 0) result = 3;
    } else {
        result = 3;
    }
    free(pixels);
    return result;
}

/* Tests: the next step, or the capture when there are none left. */
static void next_step(void) {
    while (app.capture_to && !ui_busy()) {
        if (!app.steps || !*app.steps) {
            app.exit_code = save_capture(app.capture_to);
            app.running = 0;
            return;
        }
        present(0);
        ui_step(*app.steps++, app.with);
    }
}

/* ---------- what people do ---------- */

static u32 keysym_of(u8 code, int column) {
    if (!app.keysyms || code < app.min_keycode) return 0;
    long row = (long)code - app.min_keycode;
    if (row >= app.code_count || column >= app.syms_per_code) return 0;
    return app.keysyms[row * app.syms_per_code + column];
}

static void on_key(const u8 *e) {
    static const struct {
        u32 sym;
        int key;
    } keys[] = {{0xFF08, KEY_BACK},  {0xFF09, KEY_TAB},     {0xFE20, KEY_TAB}, {0xFF0D, KEY_ENTER},     {0xFF8D, KEY_ENTER}, {0xFF1B, KEY_ESCAPE}, {0xFF50, KEY_HOME}, {0xFF51, KEY_LEFT},
                {0xFF52, KEY_UP},    {0xFF53, KEY_RIGHT},   {0xFF54, KEY_DOWN},      {0xFF55, KEY_PAGE_UP}, {0xFF56, KEY_PAGE_DOWN}, {0xFF57, KEY_END}, {0xFFC2, KEY_F5},
                {0xFFFF, KEY_DELETE}};
    u16 state = get16(e + 28);
    int shift = state & 1, lock = (state & 2) != 0, control = (state & 4) != 0;
    /* Shift, and the level of AltGr, where the keyboard has one */
    int level = state & 0x80 ? 4 : 0;
    u32 plain = keysym_of(e[1], level), sym = plain, upper = keysym_of(e[1], level + 1);
    if (shift && upper) sym = upper;
    if (lock && plain >= 'a' && plain <= 'z') sym = shift ? plain : plain - 32;
    if (!sym) return;
    for (size_t i = 0; i < sizeof(keys) / sizeof(keys[0]); i++) {
        if (keys[i].sym != sym) continue;
        ui_key(keys[i].key == KEY_HOME && (state & 8) ? KEY_FRONT : keys[i].key, 0, control, shift);
        return;
    }
    if (control) {
        if (plain >= 'a' && plain <= 'z') ui_key(KEY_LETTER, (char)plain, 1, shift);
        return;
    }
    /* Latin-1 symbols are their character; others say it */
    u32 c = sym >= 0x01000000u ? sym & 0x00FFFFFFu : sym;
    if (!((c >= 0x20 && c < 0x7F) || (c >= 0xA0 && c <= 0xFF) || (sym >= 0x01000100u && c < 0x110000))) return;
    char utf8[4];
    size_t n = c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
    static const u8 lead[] = {0, 0, 0xC0, 0xE0, 0xF0};
    for (size_t i = n - 1; i > 0; i--) {
        utf8[i] = (char)(0x80 | (c & 0x3F));
        c >>= 6;
    }
    utf8[0] = (char)(lead[n] | c);
    ui_text(utf8, n);
}

static void send_event(u32 to, const u8 event[32]) {
    request(25, 0, 11); /* SendEvent */
    put32(to);
    put32(0);
    put(event, 32);
}

static void set_u32(u8 *at, u32 v) { memcpy(at, &v, 4); }

/* A message to another window, as dragging and dropping goes. */
static void tell(u32 to, u32 type, u32 a, u32 b, u32 c, u32 d, u32 e) {
    u8 m[32] = {33, 32};
    set_u32(m + 4, to);
    set_u32(m + 8, type);
    set_u32(m + 12, a);
    set_u32(m + 16, b);
    set_u32(m + 20, c);
    set_u32(m + 24, d);
    set_u32(m + 28, e);
    send_event(to, m);
}

/* Another program wants what was copied here. */
static void on_wanted(const u8 *e) {
    u32 owner = get32(e + 12), selection = get32(e + 16), target = get32(e + 20), property = get32(e + 24);
    if (!property) property = target;
    int given = 0;
    size_t n = app.copied ? strlen(app.copied) : 0;
    u32 mine = app.window;
    app.window = owner; /* the property is on the window that asks */
    if (target == app.atom_targets) {
        u32 all[2] = {app.atom_targets, app.atom_utf8};
        set_property(property, 4, 32, all, 2);
        given = 1;
    } else if (target == app.atom_utf8 && app.copied && n < 200000) {
        set_property(property, target, 8, app.copied, n);
        given = 1;
    }
    app.window = mine;
    u8 answer[32] = {31};
    memcpy(answer + 4, e + 4, 4); /* the time */
    set_u32(answer + 8, owner);
    set_u32(answer + 12, selection);
    set_u32(answer + 16, target);
    set_u32(answer + 20, given ? property : 0);
    send_event(owner, answer);
}

static int hex(char c) { return c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : c >= 'A' && c <= 'F' ? c - 'A' + 10 : -1; }

/* The first file of a list of addresses: file:///home/me/My%20pack */
static void open_dropped(const char *data, size_t n) {
    static const char start[] = "file://";
    size_t i = sizeof(start) - 1, at = 0;
    if (n < i || memcmp(data, start, i) != 0) return;
    while (i < n && data[i] != '/') i++; /* the name of this computer, if it is said */
    char path[4096];
    for (; i < n && data[i] != '\r' && data[i] != '\n' && data[i] && at + 1 < sizeof(path); i++) {
        int high = data[i] == '%' && i + 2 < n ? hex(data[i + 1]) : -1, low = high >= 0 ? hex(data[i + 2]) : -1;
        if (low >= 0) {
            path[at++] = (char)(high * 16 + low);
            i += 2;
        } else {
            path[at++] = data[i];
        }
    }
    path[at] = '\0';
    if (at > 1) ui_open(path);
}

/* What was pasted or dropped: the server has put it in a property of the window. */
static void on_selection(const u8 *e) {
    u32 selection = get32(e + 12), property = get32(e + 20);
    int dropped = selection == app.atom_drop_selection;
    if (property) {
        request(20, 1, 6); /* GetProperty, deleting it */
        put32(app.window);
        put32(property);
        put32(0);
        put32(0);
        put32(16384);
        u8 head[32];
        u8 *data = NULL;
        size_t size = 0;
        if (wait_reply(head, &data, &size) && head[1] == 8 && data && get32(head + 16) <= size) {
            if (dropped) open_dropped((char *)data, get32(head + 16));
            else ui_text((char *)data, get32(head + 16));
        }
        free(data);
    }
    if (dropped) tell(app.dragger, app.atom_finished, app.window, property ? 1 : 0, property ? app.atom_action_copy : 0, 0, 0);
}

static void on_message(const u8 *e) {
    u32 type = get32(e + 8), a = get32(e + 12);
    if (type == app.atom_protocols && a == app.atom_delete) {
        if (ui_close()) app.running = 0;
    } else if (type == app.atom_position) {
        /* whatever is over this window can be dropped anywhere on it */
        tell(a, app.atom_status, app.window, 1, 0, 0, app.atom_action_copy);
    } else if (type == app.atom_drop) {
        app.dragger = a;
        ask_selection(app.atom_drop_selection, app.atom_uris, get32(e + 20));
    }
}

static void on_event(const u8 *e) {
    int x = (int16_t)get16(e + 24), y = (int16_t)get16(e + 26);
    switch (e[0] & 0x7F) {
    case 0: say_error(e); break;
    case 2:
        app.time = get32(e + 4);
        on_key(e);
        break;
    case 4:
        app.time = get32(e + 4);
        if (e[1] == 1) ui_mouse_down(x, y, app.time);
        else if (e[1] == 4 || e[1] == 5) ui_wheel(x, y, e[1] == 4 ? -1 : 1);
        else if ((e[1] == 2 || e[1] == 3) && ui_grab(x, y)) break;
        else if (e[1] == 2) ask_selection(1, app.atom_utf8, app.time); /* the middle button pastes what is selected */
        break;
    case 5:
        if (e[1] >= 1 && e[1] <= 3) ui_mouse_up(x, y);
        break;
    case 6: ui_mouse_move(x, y); break;
    case 12: app.exposed = 1; break;
    case 22: /* ConfigureNotify */
        if (get32(e + 8) == app.window) {
            int w = get16(e + 20), h = get16(e + 22);
            if (w > 0 && h > 0 && (w != app.w || h != app.h)) {
                app.w = w;
                app.h = h;
                app.exposed = 1;
            }
        }
        break;
    case 30: on_wanted(e); break;
    case 31: on_selection(e); break;
    case 33: on_message(e); break;
    default: break;
    }
}

/* ---------- start ---------- */

static void *load_engine(void) {
    char path[4096];
    ssize_t n = readlink("/proc/self/exe", path, sizeof(path) - 32);
    if (n <= 0) return NULL;
    path[n] = '\0';
    char *slash = strrchr(path, '/');
    if (!slash) return NULL;
    strcpy(slash + 1, "libkebitx_ffi.so");
    void *engine = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!engine) fprintf(stderr, "kebitx-app: %s\n", dlerror());
    return engine;
}

static void read_keyboard(void) {
    u8 count = (u8)(app.max_keycode - app.min_keycode + 1);
    request(101, 0, 2); /* GetKeyboardMapping */
    put8(app.min_keycode);
    put8(count);
    put16(0);
    u8 head[32];
    u8 *data = NULL;
    size_t size = 0;
    if (!wait_reply(head, &data, &size)) return;
    app.syms_per_code = head[1];
    app.code_count = count;
    if (app.syms_per_code <= 0 || size < (size_t)count * (size_t)app.syms_per_code * 4) {
        free(data);
        return;
    }
    app.keysyms = (u32 *)(void *)data; /* from malloc: fit for any type */
}

/* How large things are drawn, from the text size the desktop asks for: `Xft.dpi: 144`. */
static float desktop_scale(void) {
    request(20, 0, 6); /* GetProperty: RESOURCE_MANAGER (23) of the root */
    put32(app.root);
    put32(23);
    put32(0);
    put32(0);
    put32(16384);
    u8 head[32];
    u8 *data = NULL;
    size_t size = 0;
    float scale = 1;
    if (wait_reply(head, &data, &size) && data && head[1] == 8) {
        static const char wanted[] = "Xft.dpi:";
        size_t n = get32(head + 16), word = sizeof(wanted) - 1;
        for (size_t i = 0; n <= size && i + word < n; i++) {
            if ((i && data[i - 1] != '\n') || memcmp(data + i, wanted, word) != 0) continue;
            char number[16] = "";
            for (size_t k = 0; k + 1 < sizeof(number) && i + word + k < n && data[i + word + k] != '\n'; k++) number[k] = (char)data[i + word + k];
            float dpi = (float)atof(number);
            if (dpi >= 72 && dpi <= 400) scale = dpi / 96;
        }
    }
    free(data);
    return scale;
}

static const u8 logo[] = {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wc23-extensions"
#embed "logo96.bgra"
#pragma clang diagnostic pop
};

static void make_window(float scale) {
    app.w = (int)(1224 * scale);
    app.h = (int)(801 * scale);
    if (app.w > app.screen_w) app.w = app.screen_w;
    if (app.h > app.screen_h) app.h = app.screen_h;
    app.window = new_id();
    /* keys, buttons, the pointer's way, what has to be drawn again, and the window's size */
    u32 events = (1u << 0) | (1u << 2) | (1u << 3) | (1u << 6) | (1u << 15) | (1u << 17);
    request(1, 0, 10); /* CreateWindow, with the screen's own depth and visual */
    put32(app.window);
    put32(app.root);
    put_i16(0);
    put_i16(0);
    put16((u16)app.w);
    put16((u16)app.h);
    put16(0);
    put16(1); /* InputOutput */
    put32(0);
    put32((1u << 1) | (1u << 11)); /* background pixel, event mask */
    put32(0x08070e);
    put32(events);
    app.gc = new_id();
    request(55, 0, 5); /* CreateGC */
    put32(app.gc);
    put32(app.window);
    put32(1u << 16); /* no events about copies */
    put32(0);

    set_property(39, 31, 8, "Kebitx", 6);                                /* WM_NAME, STRING */
    set_property(intern("_NET_WM_NAME"), app.atom_utf8, 8, "Kebitx", 6); /* as the newer desktops read it */
    set_property(67, 31, 8, "kebitx-app\0Kebitx\0", 18);                  /* WM_CLASS */
    set_property(app.atom_protocols, 4, 32, &app.atom_delete, 1);        /* tell when closed, do not just cut off */
    u32 version = 5;
    set_property(intern("XdndAware"), 4, 32, &version, 1);
    u32 size[18] = {16, 0, 0, 0, 0, (u32)(1020 * scale), (u32)(680 * scale)}; /* the least it can be */
    if (size[5] > (u32)app.w) size[5] = (u32)app.w;
    if (size[6] > (u32)app.h) size[6] = (u32)app.h;
    set_property(40, 41, 32, size, 18); /* WM_NORMAL_HINTS */
    static u32 icon[2 + 96 * 96] = {96, 96};
    if (sizeof(logo) == 96 * 96 * 4) {
        memcpy(icon + 2, logo, sizeof(logo));
        for (size_t i = 2; i < 2 + 96 * 96; i++) icon[i] |= 0xFF000000u;
        set_property(intern("_NET_WM_ICON"), 6, 32, icon, 2 + 96 * 96);
    }
}

/* "es_MX.UTF-8" -> "es" */
static const char *language(void) {
    static char code[8];
    const char *names[] = {"LC_ALL", "LC_MESSAGES", "LANG"};
    for (int i = 0; i < 3; i++) {
        const char *v = getenv(names[i]);
        if (!v || !*v) continue;
        snprintf(code, sizeof(code), "%.*s", (int)strcspn(v, "_.@"), v);
        return strcmp(code, "C") == 0 || strcmp(code, "POSIX") == 0 ? "en" : code;
    }
    return "en";
}

int main(int argc, char **argv) {
    const char *path = NULL, *forced_language = NULL, *forced_theme = NULL;
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--capture") == 0 && i + 1 < argc) app.capture_to = argv[++i];
        else if (strcmp(argv[i], "--steps") == 0 && i + 1 < argc) app.steps = argv[++i];
        else if (strcmp(argv[i], "--package-to") == 0 && i + 1 < argc) app.with = argv[++i];
        else if (strcmp(argv[i], "--lang") == 0 && i + 1 < argc) forced_language = argv[++i];
        else if (strcmp(argv[i], "--theme") == 0 && i + 1 < argc) forced_theme = argv[++i];
        else path = argv[i];
    }
    if (connect_server() != 0) {
        fprintf(stderr, "kebitx-app: no X server to talk to (is DISPLAY set?)\n");
        return 4;
    }
    if (load_fonts() != 0) {
        fprintf(stderr, "kebitx-app: no TrueType font found: install one (DejaVu, Noto, Liberation), or name it in KEBITX_FONT\n");
        return 5;
    }
    app.atom_protocols = intern("WM_PROTOCOLS");
    app.atom_delete = intern("WM_DELETE_WINDOW");
    app.atom_utf8 = intern("UTF8_STRING");
    app.atom_clipboard = intern("CLIPBOARD");
    app.atom_targets = intern("TARGETS");
    app.atom_paste = intern("KEBITX_PASTE");
    app.atom_position = intern("XdndPosition");
    app.atom_status = intern("XdndStatus");
    app.atom_drop = intern("XdndDrop");
    app.atom_finished = intern("XdndFinished");
    app.atom_drop_selection = intern("XdndSelection");
    app.atom_action_copy = intern("XdndActionCopy");
    app.atom_uris = intern("text/uri-list");
    read_keyboard();
    float scale = app.capture_to ? 1 : desktop_scale();
    make_window(scale);
    if (pipe2(app.notes, O_CLOEXEC) != 0) return 4;
    signal(SIGPIPE, SIG_IGN);

    const char *home = getenv("HOME"), *config = getenv("XDG_CONFIG_HOME");
    static char settings[4096];
    if (config && *config) snprintf(settings, sizeof(settings), "%s/kebitx", config);
    else if (home) snprintf(settings, sizeof(settings), "%s/.config/kebitx", home);
    app.engine = load_engine();
    const System system = {symbol, start, post, list, show, copy, paste, home ? home : "/", settings[0] && !app.capture_to ? settings : NULL, make_folder, .watch = watch_read};
    app.running = 1;
    app.exposed = 1;
    if (ui_start(&system, language(), scale) != 0 && app.capture_to) return 2;
    ui_force(forced_language, forced_theme);
    request(8, 0, 2); /* MapWindow */
    put32(app.window);
    ui_open(path);
    next_step();

    while (app.running) {
        while (app.queue_len && app.running) {
            u8 e[32];
            memcpy(e, app.queue[app.queue_head], 32);
            app.queue_head = (app.queue_head + 1) % 256;
            app.queue_len--;
            on_event(e);
        }
        if (ui_closing()) break;
        if (!app.running) break;
        if (app.exposed || ui_dirty()) {
            int all = app.exposed;
            app.exposed = 0;
            present(all);
        }
        flush_out();
        struct pollfd fds[2] = {{app.fd, POLLIN, 0}, {app.notes[0], POLLIN, 0}};
        /* whatever comes meanwhile, what moves is called in its time */
        static int64_t next;
        int wait = ui_wait();
        struct timespec t;
        clock_gettime(CLOCK_MONOTONIC, &t);
        int64_t now = (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
        if (wait && (next <= now - 1000 || next > now + wait)) next = now + wait;
        int ready = poll(fds, 2, !wait ? -1 : next > now ? (int)(next - now) : 0);
        if (ready < 0) {
            if (errno == EINTR) continue;
            return 4;
        }
        clock_gettime(CLOCK_MONOTONIC, &t);
        now = (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
        if (wait && now >= next) {
            next = now + wait;
            ui_tick();
        }
        if (fds[1].revents & POLLIN) {
            void *note = NULL;
            if (read(app.notes[0], &note, sizeof(note)) == (ssize_t)sizeof(note) && note) {
                ui_note(note);
                next_step();
            }
        }
        if (app.running && (fds[0].revents & (POLLIN | POLLHUP))) {
            u8 m[32];
            read_all(m, 32);
            if (m[0] == 1) {
                /* an answer nobody waits for: its body must not be read as events */
                size_t more = (size_t)get32(m + 4) * 4;
                while (more) {
                    u8 skip[256];
                    size_t take = more < sizeof(skip) ? more : sizeof(skip);
                    read_all(skip, take);
                    more -= take;
                }
            } else {
                on_event(m);
            }
        }
    }
    flush_out();
    return app.exit_code;
}
