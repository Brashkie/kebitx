/* See ui.h. It shows what the engine says and decides nothing itself. */
#define _POSIX_C_SOURCE 200809L /* the clock */
#include "ui.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "draw.h"
#include "monitor.h"
#include "report.h"

typedef int (*ProgressFn)(const char *, unsigned, unsigned, void *);
typedef char *(*ReportFn)(const char *, ProgressFn, void *);
typedef char *(*WithFn)(const char *, const char *, ProgressFn, void *);
typedef char *(*OneFn)(const char *);
typedef char *(*TwoFn)(const char *, const char *);

typedef struct kebitx_view View;
typedef View *(*ViewOpenFn)(const char *, int *);
typedef void (*ViewDrawFn)(const View *, int, double, double, double, unsigned, unsigned *, int, int);

typedef char *(*ViewMovesFn)(const View *);
typedef void (*ViewPutFn)(View *, int, double);
typedef View *(*RepairViewFn)(const char *, const char *, const char *, int *);
typedef void (*ViewSlideFn)(View *, double, double, double, double, double, int, int);
typedef void (*ViewSayFn)(View *, const char *, double);

typedef enum { JOB_GALLERY, JOB_REPORT, JOB_PLAN, JOB_APPLY, JOB_UNDO, JOB_PLACES, JOB_PACKAGE, JOB_WORLD, JOB_CONVERT, JOB_COMPARE, JOB_BUILD, JOB_WATCH } JobKind;
typedef enum { VERDICT_NONE, VERDICT_GOOD, VERDICT_BAD, VERDICT_NOTHING } Verdict;

typedef struct {
    JobKind kind;
    char *path, *other;
} Job;

/* What the engine's thread tells the window. */
typedef struct {
    int done; /* 0: a step; 1: the end, with the report in `text` */
    JobKind kind;
    char *text;
    unsigned step, total;
} Note;

/* A row of the first screen, of a world or of a comparison; or a folder to choose. */
typedef struct {
    char *what, *name, *path, *more, *view;
} Place;

typedef struct {
    int count, is_problem, is_dead, is_look;
    char *what, *fix, *places, *line, *view, *repairs;
} Cause;

typedef struct {
    char text[4096];
    size_t caret, anchor; /* what is between them is selected */
} Edit;

enum {
    B_HOME,
    B_FOLDER,
    B_FILE,
    B_MONITOR,
    B_LANGUAGE,
    B_THEME,
    B_ANALYSE,
    B_SOLID, /* what is seen, as a model or as its image */
    B_FLAT,
    B_BEFORE, /* what is wrong, or as it would be repaired */
    B_AFTER,
    B_FIX, /* repairs what is chosen, and nothing else */
    B_PLAY, /* what moves it */
    B_MOVES,
    B_GRID, /* the gallery, as pictures or as a list */
    B_GROUP,
    B_SPAN, /* how much time is seen: there are three */
    B_SPAN_LAST = B_SPAN + MONITOR_SPANS - 1,
    /* the bar, from here to B_BUILD */
    B_PREVIEW,
    B_APPLY,
    B_UNDO,
    B_SHOW,
    B_COPY,
    B_PACKAGE,
    B_WORLD,
    B_CONVERT,
    B_COMPARE,
    B_GALLERY,
    B_BUILD,
    B_CANCEL,
    B_USE,
    B_BACK,
    B_ACCESS,
    BUTTONS
};
#define TILES 5

/* A question, or a list to choose from, over everything else. */
typedef enum { ASK_NOTHING, ASK_APPLY, ASK_UNDO, ASK_CONVERT, ASK_BASE, ASK_TARGET, ASK_TRUST, ASK_LANGUAGE, ASK_MOVES, ASK_SAYS, ASK_PACKAGE, ASK_CLOSE, ASK_TOLD } Asking;
typedef enum { BROWSE_NOTHING, BROWSE_FOLDER, BROWSE_FILE, BROWSE_BEFORE, BROWSE_PACKAGE } Browsing;
typedef enum { FOCUS_LIST, FOCUS_PATH, FOCUS_FILTER, FOCUS_BUTTON } Focus;
typedef enum { PULL_NOTHING, PULL_TEXT, PULL_BAR, PULL_VIEW, PULL_TIME, PULL_SLIDE } Pulling;

typedef struct {
    uint32_t back, rail, card, field, line, text, dim, accent, accent2, alt, good, bad, warn, primary_a, primary_b, on_primary;
} Palette;

static const Palette night = {0x08070e, 0x0c0a15, 0x120f1f, 0x0d0b17, 0x2e2648, 0xeeeafa, 0x988fb2, 0xa78bfa,
                              0xc084fc, 0x67d4e8, 0x34d399, 0xfb7185, 0xfbbf24, 0x8b5cf6, 0x6d28d9, 0xffffff};
static const Palette day = {0xf5f3fb, 0xffffff, 0xffffff, 0xf9f8fd, 0xdbd5ec, 0x18122c, 0x5c5476, 0x6d28d9,
                            0x9333ea, 0x087c9e, 0x04805a, 0xc81e3c, 0xaa6900, 0x7c3aed, 0x5b21b6, 0xffffff};

static const unsigned char logo[] = {
#ifdef LOGO_AS_NUMBERS
#include "logo96.inc" /* a compiler with no #embed: the build writes it from the picture */
#else
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wc23-extensions"
#embed "logo96.bgra"
#pragma clang diagnostic pop
#endif
};

#define ITEMS_MOST 160
#define RECENT_MOST 6
#define SAYS_MOST 40
#define THUMBS_MOST 192
/* what is said of a creature, after the buttons and the chips, for the keyboard */
#define STOP_SAYS 2000

static struct {
    System system;
    struct {
        ReportFn report, world, gallery;
        ViewOpenFn view_open;
        ViewDrawFn view_draw;
        ViewMovesFn view_moves, view_asks;
        ViewSayFn view_say;
        ViewPutFn view_put;
        ViewSlideFn view_slide;
        RepairViewFn repair_view;
        void (*view_close)(View *);
        OneFn plan, undo, convert_plan;
        TwoFn apply, package, build, plan_of;
        WithFn convert, compare;
        char *(*places)(void);
        void (*string_free)(char *);
        int (*set_language)(const char *);
        const char *(*languages)(void);
        const char *(*tr)(const char *);
    } engine;
    int ready;
    float scale;
    int w, h, dirty; /* 2: only what is seen of a model */
    const uint32_t *drawn; /* where it was last drawn, whole */
    Palette c;
    char theme[8], language[8];

    int busy, closing;
    JobKind running;
    int cancel; /* read and written as one, from both threads */
    unsigned step, steps;
    int phase;

    char *path, *opened, *package, *fingerprint, *backup, *made, *targets, *commands;
    int can_inspect, can_convert, can_compare, can_look;

    char *header, *summary, *detail, *details;
    Verdict verdict;
    int has_report, home, outcome /* of a repair, or of its undo */, inspecting, converted, gallery, by_cause;
    Report report;
    const char *row_label;
    Place *places;
    size_t place_count;
    Cause *causes;
    size_t cause_count;
    char *shortcuts[2];

    size_t *view;
    size_t view_count;
    int tile, tiles_known;
    size_t tile_counts[TILES];
    long chosen, top, detail_top, detail_lines;

    Edit path_box, filter;
    Focus focus;
    int focus_id; /* the button, or BUTTONS and the kind */
    int keyed;    /* the keyboard is in use: what it is on is shown */
    Pulling pulling;

    Browsing browsing;
    char folder[4096];
    char *kept_header, *kept_summary;

    /* what is chosen, to be seen: a model to be turned, an image to be moved, or both */
    struct {
        View *open;
        View *other; /* the same once repaired, or before it; NULL: there is none */
        int after;   /* is what is seen the one repaired? */
        int what, flat, moved;
        struct {
            double turn, tilt, zoom;
        } from[2]; /* the model, the image */
        uint32_t *pixels; /* as it was last drawn */
        int w, h, stale;
        uint32_t ground;
        int x, y;
        /* what can move it, and where it is in that */
        struct {
            char *name, *needs;
            double length; /* in seconds; 0: it has no end */
            int repeats, walks;
        } moves[ITEMS_MOST];
        int move_count, now; /* -1: at rest */
        int mixed;           /* the first is all it plays at once */
        /* what is said of it then: is it sneaking? */
        struct {
            char *name;
            double value;
            Rect at;
        } says[SAYS_MOST];
        int say_count;
        Rect more; /* those there was no room for */
        int playing, flickers;
        double time, clock; /* in seconds: since it began, and when that was last looked at */
    } stage;

    /* small pictures of the rows, drawn when they are first seen */
    struct {
        char *view; /* what is drawn; NULL: the place is free */
        int side;
        uint32_t ground, seen;
        uint32_t *pixels; /* NULL: it cannot be drawn */
    } thumbs[THUMBS_MOST];
    uint32_t moment;
    int grid;

    /* what the computer is doing, over whatever was open */
    struct {
        int open, asked; /* asked: a reading is on its way */
        double last;
        Watch got;
        Rect at;
        MonitorState state;
        char head[256], body[512];
    } watch;

    Asking asking;
    char *question, *body;
    char *items[ITEMS_MOST], *values[ITEMS_MOST];
    int item_count, item;
    char *pending; /* what the answer is about */
    Rect item_rects[ITEMS_MOST], yes, no, ask_card;

    Rect buttons[BUTTONS], tiles[TILES], path_rect, hero, filter_rect, list, rows, detail_rect, view_rect, moves_rect, time_rect, fix_rect;
    int shown[BUTTONS], compact, cards, stacked, hero_head, hero_body;
    /* what is under the pointer */
    int mouse_x, mouse_y, hot, hot_tile, hot_empty, hot_item, hot_answer;
    long hot_row;
    int copied, on_no;
    Rect area;
    int area_known, narrow, locked;
    int slide; /* how much of the first row is above the list, in pixels */
    struct {
        int down, dragging, x, y, from_x, from_y, pinching;
        double wide; /* between two fingers */
        uint32_t time;
        float speed, rest; /* pixels a millisecond, and what is left to move */
        int detail;        /* it moves the text below, not the list */
        int view;          /* or turns what is seen */
        int moment;        /* or goes through its animation */
    } finger;
    uint32_t last_click;
    long last_row;
} ui;

/* ---------- text ---------- */

static char *copy_of(const char *s) {
    if (!s) return NULL;
    size_t n = strlen(s) + 1;
    char *out = malloc(n);
    if (out) memcpy(out, s, n);
    return out;
}

static void set(char **slot, const char *s) {
    char *copy = copy_of(s);
    free(*slot);
    *slot = copy;
}

static const char *T(const char *english) { return ui.engine.tr ? ui.engine.tr(english) : english; }

/* `{0}`, `{1}` in a text, replaced, in new memory. */
static char *filled(const char *text, int count, ...) {
    const char *values[4] = {"", "", "", ""};
    va_list list;
    va_start(list, count);
    for (int i = 0; i < count && i < 4; i++) values[i] = va_arg(list, const char *);
    va_end(list);
    size_t size = strlen(text) + 1;
    for (int i = 0; i < 4; i++) size += strlen(values[i]) * 2;
    char *out = malloc(size), *to = out;
    if (!out) return NULL;
    for (const char *p = text; *p && (size_t)(to - out) + 1 < size;) {
        if (p[0] == '{' && p[1] >= '0' && p[1] < '0' + count && p[2] == '}') {
            const char *v = values[p[1] - '0'];
            size_t n = strlen(v), room = size - (size_t)(to - out) - 1;
            if (n > room) n = room;
            memcpy(to, v, n);
            to += n;
            p += 3;
        } else {
            *to++ = *p++;
        }
    }
    *to = '\0';
    return out;
}

static char lower(char c) { return c >= 'A' && c <= 'Z' ? (char)(c + 32) : c; }

/* Is `part` in `text`, whatever the case of its plain letters? */
static int has_text(const char *text, const char *part) {
    if (!*part) return 1;
    if (!text) return 0;
    for (; *text; text++) {
        size_t i = 0;
        while (part[i] && lower(text[i]) == lower(part[i])) i++;
        if (!part[i]) return 1;
    }
    return 0;
}

/* 381738682 cannot be read at a glance. */
static char *grouped(const char *digits) {
    size_t n = strlen(digits);
    for (size_t i = 0; i < n; i++)
        if (digits[i] < '0' || digits[i] > '9') return copy_of(digits);
    const char *mark = strcmp(ui.language, "en") == 0 || strcmp(ui.language, "zh") == 0 ? "," : strcmp(ui.language, "fr") == 0 || strcmp(ui.language, "ru") == 0 ? " " : ".";
    char *out = malloc(n * 2 + 1), *to = out;
    if (!out) return NULL;
    for (size_t i = 0; i < n; i++) {
        if (i && (n - i) % 3 == 0) *to++ = *mark;
        *to++ = digits[i];
    }
    *to = '\0';
    return out;
}

static const char *last_name(const char *path) {
    const char *name = path;
    for (const char *p = path; *p; p++)
        if ((*p == '/' || *p == '\\') && p[1]) name = p + 1;
    return name;
}

/* ---------- settings ---------- */

static int settings_file(char *out, size_t room, const char *name) {
    if (!ui.system.settings) return -1;
    return (size_t)snprintf(out, room, "%s/%s", ui.system.settings, name) < room ? 0 : -1;
}

static void save_text(const char *name, const char *text) {
    char path[4096];
    if (settings_file(path, sizeof(path), name) != 0) return;
    ui.system.make_folder(ui.system.settings);
    FILE *f = fopen(path, "wb");
    if (!f) return;
    fputs(text, f);
    fclose(f);
}

static void load_word(const char *name, char *out, size_t room) {
    char path[4096];
    if (settings_file(path, sizeof(path), name) != 0) return;
    FILE *f = fopen(path, "rb");
    if (!f) return;
    char word[8] = "";
    if (fgets(word, sizeof(word), f)) {
        word[strcspn(word, "\r\n")] = '\0';
        if (word[0]) snprintf(out, room, "%s", word);
    }
    fclose(f);
}

static int recent_read(char lines[RECENT_MOST][4096]) {
    char path[4096];
    int n = 0;
    if (settings_file(path, sizeof(path), "recent") != 0) return 0;
    FILE *f = fopen(path, "rb");
    if (!f) return 0;
    while (n < RECENT_MOST && fgets(lines[n], 4096, f)) {
        lines[n][strcspn(lines[n], "\r\n")] = '\0';
        if (lines[n][0]) n++;
    }
    fclose(f);
    return n;
}

static void recent_add(const char *path) {
    static char lines[RECENT_MOST][4096];
    if (!path || !ui.system.settings || strchr(path, '\n')) return;
    int n = recent_read(lines);
    size_t room = strlen(path) + 2 + (size_t)RECENT_MOST * 4098;
    char *all = malloc(room);
    if (!all) return;
    size_t at = (size_t)snprintf(all, room, "%s\n", path);
    for (int i = 0, kept = 1; i < n && kept < RECENT_MOST; i++) {
        if (strcmp(lines[i], path) == 0) continue;
        at += (size_t)snprintf(all + at, room - at, "%s\n", lines[i]);
        kept++;
    }
    save_text("recent", all);
    free(all);
}

/* ---------- what is in the list ---------- */

static int place_rows(void) { return ui.browsing || ui.home || ui.inspecting; }
static int use_causes(void) { return !place_rows() && ui.has_report && ui.by_cause && ui.cause_count > 0; }

static size_t row_total(void) {
    if (place_rows()) return ui.place_count;
    if (use_causes()) return ui.cause_count;
    return ui.has_report ? ui.report.row_count : 0;
}

static const char *row_kind(size_t i) {
    if (place_rows()) return ui.places[i].what;
    if (use_causes()) {
        const Cause *c = &ui.causes[i];
        return c->is_problem ? ui.row_label : c->is_look ? "Looks wrong" : c->is_dead ? "Does nothing" : "Note";
    }
    const Row *row = &ui.report.rows[i];
    return row->is_problem ? ui.row_label : row->is_look ? "Looks wrong" : row->is_dead ? "Does nothing" : "Note";
}

static const char *row_text(size_t i) {
    const char *text = place_rows() ? ui.places[i].name : use_causes() ? ui.causes[i].line : ui.report.rows[i].text;
    return text ? text : "";
}

static int row_tile(size_t i) {
    const char *what = row_kind(i);
    if (ui.browsing) return 0;
    if (ui.gallery) return strcmp(what, "Model") == 0 ? 1 : 2;
    if (ui.converted == 3) return strcmp(what, "New problem") == 0 || strcmp(what, "Pack gone") == 0 ? 1 : strcmp(what, "Fixed") == 0 ? 2 : 3;
    if (ui.converted == 2) return strcmp(what, "File converted") == 0 ? 1 : strcmp(what, "File to adapt") == 0 ? 2 : 3;
    if (ui.converted) return strncmp(what, "Block", 5) == 0 ? 1 : strncmp(what, "Entity", 6) == 0 ? 2 : 3;
    if (ui.inspecting) return strcmp(what, "Block") == 0 ? 1 : strcmp(what, "Entity") == 0 ? 2 : 3;
    if (ui.home) return strstr(what, "orld") ? 1 : strstr(what, "ehavior") ? 2 : strstr(what, "esource") ? 3 : 0;
    if (use_causes()) return ui.causes[i].is_problem ? 1 : ui.causes[i].is_look ? 2 : ui.causes[i].is_dead ? 3 : 4;
    const Row *row = &ui.report.rows[i];
    return row->is_problem ? 1 : row->is_look ? 2 : row->is_dead ? 3 : 4;
}

static const char *tile_label(int i) {
    static const char *const report[TILES] = {"All", "Problems", "Looks wrong", "Do nothing", "Notes"};
    static const char *const gallery[TILES] = {"All", "Models", "Textures"};
    static const char *const home[TILES] = {"All", "Worlds", "Behavior packs", "Resource packs"};
    static const char *const world[TILES] = {"All", "Block types", "Entity types", "Block entity types"};
    static const char *const converted[TILES] = {"All", "In blocks", "In entities", "In contents"};
    static const char *const pack[TILES] = {"All", "Converted", "To adapt", "To rebuild"};
    static const char *const compared[TILES] = {"All", "Fail now", "Fixed", "Other changes"};
    const char *const *of = ui.gallery ? gallery : ui.converted == 3 ? compared : ui.converted == 2 ? pack : ui.converted ? converted : ui.inspecting ? world : ui.home ? home : report;
    return of[i] ? T(of[i]) : "";
}

static uint32_t tile_tone(int i) {
    if (i == 0) return ui.c.accent;
    if (ui.gallery) return i == 1 ? ui.c.accent2 : ui.c.good;
    if (ui.converted == 3) return i == 1 ? ui.c.bad : i == 2 ? ui.c.good : ui.c.alt;
    if (ui.converted == 2) return i == 1 ? ui.c.good : i == 2 ? ui.c.warn : ui.c.bad;
    if (ui.inspecting) return i == 1 ? ui.c.accent : i == 2 ? ui.c.good : ui.c.alt;
    if (ui.home) return i == 1 ? ui.c.alt : i == 2 ? ui.c.accent2 : ui.c.good;
    if (i == 1) return ui.tiles_known && ui.tile_counts[1] == 0 ? ui.c.good : ui.c.bad;
    return i == 2 ? ui.c.warn : i == 3 ? ui.c.alt : ui.c.dim;
}

static void close_view(void) {
    if (ui.stage.open) ui.engine.view_close(ui.stage.open);
    if (ui.stage.other) ui.engine.view_close(ui.stage.other);
    ui.stage.open = ui.stage.other = NULL;
    ui.stage.after = 0;
    for (int i = 0; i < ui.stage.move_count; i++) free(ui.stage.moves[i].name), free(ui.stage.moves[i].needs);
    for (int i = 0; i < ui.stage.say_count; i++) free(ui.stage.says[i].name);
    ui.stage.move_count = ui.stage.playing = ui.stage.flickers = ui.stage.say_count = ui.stage.mixed = 0;
    ui.stage.now = -1;
    ui.stage.time = 0;
}

static double seconds_now(void) {
    struct timespec t = {0};
#ifdef _WIN32
    timespec_get(&t, TIME_UTC);
#else
    clock_gettime(CLOCK_MONOTONIC, &t);
#endif
    return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

/* The next part of a line, up to a tab: in new memory, and `*from` after it. */
static char *next_part(const char **from) {
    size_t n = strcspn(*from, "\t\n");
    char *out = malloc(n + 1);
    if (out) memcpy(out, *from, n), out[n] = '\0';
    *from += n;
    if (**from == '\t') ++*from;
    return out;
}

static void learn_moves(void) {
    char *all = ui.engine.view_moves(ui.stage.open);
    for (const char *p = all; p && *p && ui.stage.move_count < ITEMS_MOST - 1;) {
        char *parts[5];
        for (int i = 0; i < 5; i++) parts[i] = next_part(&p);
        p += strcspn(p, "\n");
        if (*p) p++;
        int i = ui.stage.move_count;
        if (parts[0] && parts[4]) {
            ui.stage.moves[i].name = parts[0];
            ui.stage.moves[i].length = parts[1] ? strtod(parts[1], NULL) : 0;
            ui.stage.moves[i].repeats = parts[2] && parts[2][0] != '0';
            if (!i) ui.stage.mixed = parts[2] && parts[2][0] == '2';
            ui.stage.moves[i].walks = parts[3] && parts[3][0] == '1';
            ui.stage.moves[i].needs = parts[4];
            ui.stage.move_count++;
        } else {
            free(parts[0]), free(parts[4]);
        }
        for (int k = 1; k < 4; k++) free(parts[k]);
    }
    if (all) ui.engine.string_free(all);
    all = ui.stage.mixed ? ui.engine.view_asks(ui.stage.open) : NULL;
    for (const char *p = all; p && *p && ui.stage.say_count < SAYS_MOST;) {
        char *name = next_part(&p), *value = next_part(&p);
        p += strcspn(p, "\n");
        if (*p) p++;
        if (name && value) ui.stage.says[ui.stage.say_count++].name = name, ui.stage.says[ui.stage.say_count - 1].value = strtod(value, NULL);
        else free(name);
        free(value);
    }
    if (all) ui.engine.string_free(all);
}

/* Is all it plays at once what is seen? */
static int is_mixed(void) { return ui.stage.mixed && ui.stage.now == 0; }

/* `query.is_sneaking`, as people say it: "Sneaking". */
static const char *say_words(int i) {
    static char words[96];
    const char *name = ui.stage.says[i].name, *dot = strchr(name, '.');
    if (strcmp(name, "query.is_moving") == 0) return T("Walking");
    name = dot ? dot + 1 : name;
    if (strncmp(name, "is_", 3) == 0) name += 3;
    snprintf(words, sizeof(words), "%s", name);
    for (char *p = words; *p; p++)
        if (*p == '_' || *p == '.') *p = ' ';
    if (words[0] >= 'a' && words[0] <= 'z') words[0] -= 32;
    return T(words);
}

/* Is there a time to go through? */
static int has_time(void) { return ui.stage.open && !ui.stage.flat && (ui.stage.move_count > 0 || ui.stage.flickers); }

/* Puts the model as it is at its moment. */
static void put_view(void) {
    ui.engine.view_put(ui.stage.open, ui.stage.now, ui.stage.time);
    if (ui.stage.other) ui.engine.view_put(ui.stage.other, ui.stage.now, ui.stage.time);
    ui.stage.stale = 1;
    if (!ui.dirty) ui.dirty = 2;
}

static void play(int on) {
    ui.stage.playing = on;
    ui.stage.clock = seconds_now();
    ui.dirty = 1;
}

/* Begins an animation; -1: none. */
static void play_move(int move) {
    ui.stage.now = move;
    ui.stage.time = 0;
    play(move >= 0 || ui.stage.flickers);
    put_view();
}

/* Says yes to what was no, and the other way round. */
static void say_other(int i) {
    if (i < 0 || i >= ui.stage.say_count) return;
    ui.stage.says[i].value = ui.stage.says[i].value != 0 ? 0 : 1;
    ui.engine.view_say(ui.stage.open, ui.stage.says[i].name, ui.stage.says[i].value);
    if (ui.stage.other) ui.engine.view_say(ui.stage.other, ui.stage.says[i].name, ui.stage.says[i].value);
    put_view();
    ui.dirty = 1;
}

/* The one that shows most by itself: a walk by its name, of one who walks, or with a beginning and an end. */
static int best_move(void) {
    int best = 0, most = -1;
    if (ui.stage.mixed) return 0;
    for (int i = 0; i < ui.stage.move_count; i++) {
        int worth = (ui.stage.moves[i].walks && ui.stage.moves[i].length > 0 ? 16 : 0) + (has_text(ui.stage.moves[i].name, "walk") ? 8 : 0) + (ui.stage.moves[i].walks ? 4 : ui.stage.moves[i].length > 0 ? 2 : 0) + !*ui.stage.moves[i].needs;
        if (worth > most) best = i, most = worth;
    }
    return best;
}

/* Goes on by the time that went by. */
static void move_on(double by) {
    double length = ui.stage.now >= 0 ? ui.stage.moves[ui.stage.now].length : 0;
    ui.stage.time += by;
    if (ui.stage.now >= 0 && !ui.stage.moves[ui.stage.now].repeats && length > 0 && ui.stage.time >= length && !ui.stage.flickers) {
        ui.stage.time = length;
        play(0);
    }
    put_view();
}

static void look_from_front(int flat) {
    ui.stage.from[flat].turn = flat ? 0 : 215;
    ui.stage.from[flat].tilt = flat ? 0 : 18;
    ui.stage.from[flat].zoom = 1;
    if (!flat) ui.engine.view_slide(ui.stage.open, 0, 0, 1, 0, 0, 0, 0);
    if (!flat && ui.stage.other) ui.engine.view_slide(ui.stage.other, 0, 0, 1, 0, 0, 0, 0);
    ui.stage.stale = 1;
    ui.dirty = 1;
}

/* From what is wrong to the same repaired, or back: from the same place, at the same moment. */
static void see_after(int after) {
    if (!ui.stage.other || ui.stage.after == after) return;
    View *was = ui.stage.open;
    ui.stage.open = ui.stage.other;
    ui.stage.other = was;
    ui.stage.after = after;
    ui.stage.stale = 1;
    ui.dirty = 1;
}

/* Opens what a row says can be seen, or nothing; and as it would be with those repairs. */
static void see(const char *key, const char *repairs) {
    close_view();
    if (!key || !*key) return;
    ui.stage.open = ui.engine.view_open(key, &ui.stage.what);
    if (!ui.stage.open) return;
    if (repairs && *repairs && ui.path) ui.stage.other = ui.engine.repair_view(ui.path, repairs, key, NULL);
    ui.stage.flickers = ui.stage.what >> 2 & 1;
    ui.stage.what &= 3;
    ui.stage.flat = ui.stage.what == 2;
    learn_moves();
    /* a texture that moves does in the game, always; a model, when one asks for it */
    if (ui.stage.flickers) play(1);
    /* what is looked at for itself is seen alive; what is wrong, still */
    else if (ui.gallery && ui.stage.move_count && (ui.stage.mixed || ui.stage.moves[best_move()].walks)) play_move(best_move());
    look_from_front(0);
    look_from_front(1);
    if (ui.fingerprint) see_after(1); /* a preview shows what it would do */
}

static void rebuild_view(void) {
    close_view();
    size_t total = row_total();
    free(ui.view);
    ui.view = malloc((total ? total : 1) * sizeof(size_t));
    ui.view_count = 0;
    for (size_t i = 0; ui.view && i < total; i++) {
        const char *wanted = ui.filter.text;
        if (!ui.browsing && ui.tile && row_tile(i) != ui.tile) continue;
        if (has_text(T(row_kind(i)), wanted) || has_text(row_text(i), wanted) || (place_rows() && has_text(ui.places[i].path, wanted)) || (use_causes() && has_text(ui.causes[i].places, wanted)))
            ui.view[ui.view_count++] = i;
    }
    ui.chosen = ui.hot_row = -1;
    ui.top = ui.slide = 0;
    ui.finger.speed = 0;
    ui.dirty = 1;
}

static void refresh_list(void) {
    ui.tile = 0;
    ui.filter.text[0] = '\0';
    ui.filter.caret = ui.filter.anchor = 0;
    memset(ui.tile_counts, 0, sizeof(ui.tile_counts));
    size_t total = row_total();
    for (size_t i = 0; i < total; i++) {
        size_t weight = use_causes() ? (size_t)ui.causes[i].count : 1;
        int tile = row_tile(i);
        ui.tile_counts[0] += weight;
        if (tile) ui.tile_counts[tile] += weight;
    }
    ui.tiles_known = !ui.browsing && (place_rows() || ui.has_report);
    rebuild_view();
}

static void set_detail(const char *text) {
    set(&ui.detail, text);
    ui.detail_top = 0;
    ui.dirty = 1;
}

static void free_places(void) {
    for (size_t i = 0; i < ui.place_count; i++) {
        free(ui.places[i].what);
        free(ui.places[i].name);
        free(ui.places[i].path);
        free(ui.places[i].more);
        free(ui.places[i].view);
    }
    free(ui.places);
    ui.places = NULL;
    ui.place_count = 0;
}

static void add_place(const char *what, const char *name, const char *path, const char *more, const char *view) {
    if (ui.place_count % 64 == 0) {
        Place *grown = realloc(ui.places, (ui.place_count + 64) * sizeof(Place));
        if (!grown) return;
        ui.places = grown;
    }
    Place p = {copy_of(what), copy_of(name), copy_of(path), copy_of(more), copy_of(view)};
    if (!p.what || !p.name || !p.path) {
        free(p.what);
        free(p.name);
        free(p.path);
        free(p.more);
        free(p.view);
        return;
    }
    ui.places[ui.place_count++] = p;
}

/* One note of the engine: what\tname\tpath, and perhaps \tmore, its lines apart by \x1f, and \tview. */
static void add_note(char *note) {
    char *name = strchr(note, '\t'), *path = name ? strchr(name + 1, '\t') : NULL;
    if (!path) return;
    *name++ = '\0';
    *path++ = '\0';
    char *more = strchr(path, '\t'), *view = NULL;
    if (more) {
        *more++ = '\0';
        view = strchr(more, '\t');
        if (view) *view++ = '\0';
        for (char *p = more; *p; p++)
            if (*p == '\x1f') *p = '\n';
    }
    if (strcmp(note, "Shortcut") == 0) {
        int slot = ui.shortcuts[0] ? 1 : 0;
        if (!ui.shortcuts[slot]) ui.shortcuts[slot] = copy_of(path);
        return;
    }
    char *amount = ui.home ? NULL : grouped(path);
    add_place(note, name, amount ? amount : path, more, view);
    free(amount);
}

static void forget_report(void) {
    close_view();
    ui.home = ui.inspecting = ui.converted = ui.gallery = ui.outcome = 0;
    ui.browsing = BROWSE_NOTHING;
    set(&ui.made, NULL);
    for (size_t i = 0; i < ui.cause_count; i++) {
        free(ui.causes[i].what);
        free(ui.causes[i].fix);
        free(ui.causes[i].places);
        free(ui.causes[i].line);
        free(ui.causes[i].view);
        free(ui.causes[i].repairs);
    }
    free(ui.causes);
    ui.causes = NULL;
    ui.cause_count = 0;
    if (ui.has_report) report_free(&ui.report);
    ui.has_report = 0;
    ui.view_count = 0;
    ui.tiles_known = 0;
    ui.chosen = -1;
    ui.verdict = VERDICT_NONE;
    set_detail(NULL);
}

static void forget_open(void) {
    ui.can_inspect = ui.can_convert = ui.can_compare = ui.can_look = 0;
    set(&ui.targets, NULL);
    set(&ui.commands, NULL);
    set(&ui.opened, NULL);
    set(&ui.package, NULL);
}

/* The engine's lines, " | " between them, without those that count nothing: a copied report has all. */
static char *without_zeros(const char *summary) {
    char *out = summary ? malloc(strlen(summary) * 2 + 1) : NULL, *to = out; /* a separator grows by a byte */
    for (const char *p = summary; out && p && *p;) {
        const char *end = strstr(p, " | ");
        size_t n = end ? (size_t)(end - p) : strlen(p);
        int nothing = (n > 3 && memcmp(p + n - 3, ": 0", 3) == 0) || (n > 4 && memcmp(p + n - 4, "\xEF\xBC\x9A" "0", 4) == 0); /* the colon of Chinese */
        if (!nothing) {
            if (to != out) memcpy(to, " \xC2\xB7 ", 4), to += 4;
            memcpy(to, p, n);
            to += n;
        }
        p += n + (end ? 3 : 0);
    }
    if (out) *to = '\0';
    return out;
}

static void say(const char *header, const char *summary, Verdict verdict) {
    char *tidy = without_zeros(summary);
    set(&ui.header, header);
    free(ui.summary);
    ui.summary = tidy;
    ui.verdict = verdict;
    ui.dirty = 1;
}

/* The engine's causes: count\twhat\tfix\tplaces, and perhaps \tview\trepairs. */
static void keep_causes(void) {
    ui.causes = calloc(ui.report.cause_count + 1, sizeof(Cause));
    for (size_t i = 0; ui.causes && i < ui.report.cause_count; i++) {
        char *copy = copy_of(ui.report.causes[i].text);
        char *what = copy ? strchr(copy, '\t') : NULL, *fix = what ? strchr(what + 1, '\t') : NULL, *places = fix ? strchr(fix + 1, '\t') : NULL;
        if (places) {
            *what++ = '\0';
            *fix++ = '\0';
            *places++ = '\0';
            char *view = strchr(places, '\t');
            if (view) *view++ = '\0';
            char *repairs = view ? strchr(view, '\t') : NULL;
            if (repairs) *repairs++ = '\0';
            int count = atoi(copy);
            char *line = NULL;
            if (count > 1) {
                size_t room = strlen(what) + 32;
                line = malloc(room);
                if (line) snprintf(line, room, "%s  (%d)", what, count);
            } else {
                line = copy_of(what);
            }
            ui.causes[ui.cause_count++] = (Cause){count, ui.report.causes[i].is_problem, ui.report.causes[i].is_dead, ui.report.causes[i].is_look, copy_of(what), copy_of(fix), copy_of(places), line, copy_of(view), copy_of(repairs)};
        }
        free(copy);
    }
}

static int keep_report(const char *json, const char *label) {
    forget_report();
    Report r;
    if (!json || report_parse(json, &r) != 0) return 0;
    ui.report = r;
    ui.has_report = 1;
    ui.row_label = label;
    keep_causes();
    refresh_list();
    return 1;
}

/* ---------- what the engine answers ---------- */

static const char *no_answer(void) { return T("Check the folder: the engine gave no answer."); }

static void choose_row(long row);
static void show_chosen(void);

static void show_analysis(const char *json) {
    if (!keep_report(json, "Problem")) {
        say(T("The engine could not read that"), T("Check the path: it must be a folder, or a .jar or .zip file."), VERDICT_NOTHING);
        set(&ui.path, NULL);
        return;
    }
    const Report *r = &ui.report;
    if (r->path && ui.path && strcmp(r->path, ui.path) != 0) {
        /* a file of the game: from here on, what it holds */
        set(&ui.opened, ui.path);
        set(&ui.path, r->path);
    }
    ui.can_inspect = r->inspect;
    ui.can_convert = r->convert;
    ui.can_compare = r->compare;
    ui.can_look = r->gallery;
    set(&ui.package, r->package);
    set(&ui.targets, r->targets);
    set(&ui.commands, r->targets ? r->details : NULL);
    if (r->cancelled) {
        say(T("Analysis cancelled"), T("Nothing was changed."), VERDICT_NOTHING);
        return;
    }
    if (r->nothing) {
        say(r->kind, r->summary, r->inspect || r->targets ? VERDICT_NONE : VERDICT_NOTHING);
        ui.tiles_known = 0;
        if (r->inspect || r->targets) recent_add(ui.opened ? ui.opened : ui.path);
        else set(&ui.path, NULL);
        return;
    }
    size_t dead = 0, looks = 0;
    for (size_t i = 0; i < r->row_count; i++) dead += r->rows[i].is_dead ? 1 : 0, looks += r->rows[i].is_look ? 1 : 0;
    char number[32];
    snprintf(number, sizeof(number), "%ld", r->broken);
    char *line = r->broken == 0 ? copy_of(T("OK: nothing proven broken")) : r->broken == 1 ? copy_of(T("1 problem")) : filled(T("{0} problems"), 1, number);
    snprintf(number, sizeof(number), "%zu", dead);
    char *extra = dead == 0 ? NULL : dead == 1 ? copy_of(T("1 that does nothing")) : filled(T("{0} that do nothing"), 1, number);
    snprintf(number, sizeof(number), "%zu", looks);
    char *wrong = looks == 0 ? NULL : looks == 1 ? copy_of(T("1 thing that looks wrong")) : filled(T("{0} things that look wrong"), 1, number);
    const char *parts[] = {line, wrong, extra};
    size_t room = strlen(r->kind) + 16;
    for (int i = 0; i < 3; i++) room += parts[i] ? strlen(parts[i]) + 2 : 0;
    char *head = malloc(room);
    size_t at = head ? (size_t)snprintf(head, room, "%s: ", r->kind) : 0;
    for (int i = 0, some = 0; head && i < 3; i++)
        if (parts[i]) at += (size_t)snprintf(head + at, room - at, some++ ? ", %s" : "%s", parts[i]);
    free(wrong);
    say(head, r->summary, r->broken ? VERDICT_BAD : looks ? VERDICT_NOTHING : VERDICT_GOOD);
    if (!ui.system.touch && ui.view_count) choose_row(0); /* the first is the worst: it opens by itself */
    recent_add(ui.opened ? ui.opened : ui.path);
    free(line);
    free(extra);
    free(head);
}

static void show_plan(const char *json) {
    if (!keep_report(json, "Change")) {
        say(T("The engine could not plan a repair"), T("Nothing was changed."), VERDICT_NOTHING);
        return;
    }
    size_t changes = ui.report.row_count;
    if (!changes) {
        say(T("Nothing to repair"), ui.report.summary, VERDICT_NOTHING);
        return;
    }
    char number[32];
    snprintf(number, sizeof(number), "%zu", changes);
    char *head = changes == 1 ? copy_of(T("Repair preview: 1 change. Nothing has been written.")) : filled(T("Repair preview: {0} changes. Nothing has been written."), 1, number);
    set(&ui.fingerprint, ui.report.fingerprint);
    ui.by_cause = 1;
    refresh_list();
    ui.tiles_known = 0; /* all of them are changes */
    if (!ui.system.touch) choose_row(0);
    say(head, ui.report.summary, VERDICT_NONE);
    free(head);
}

static void show_outcome(const char *json, const char *unreadable) {
    if (!keep_report(json, "New problem")) {
        say(unreadable, no_answer(), VERDICT_NOTHING);
        return;
    }
    ui.outcome = 1;
    if (ui.report.kept) set(&ui.backup, ui.report.backup);
    say(ui.report.kind, ui.report.summary, ui.report.kept ? VERDICT_GOOD : VERDICT_NONE);
}

static void show_made(const char *json, const char *unreadable) {
    if (!keep_report(json, "Problem")) {
        say(unreadable, no_answer(), VERDICT_NOTHING);
        return;
    }
    say(ui.report.kind, ui.report.summary, ui.report.package_file ? VERDICT_GOOD : VERDICT_NOTHING);
    set(&ui.made, ui.report.package_file);
    ui.tiles_known = 0;
}

static void show_world(const char *json) {
    if (!keep_report(json, "Note")) {
        say(T("Could not read the world"), no_answer(), VERDICT_NOTHING);
        return;
    }
    const Report *r = &ui.report;
    if (r->cancelled) {
        say(T("Analysis cancelled"), T("Nothing was changed."), VERDICT_NOTHING);
        ui.tiles_known = 0;
        return;
    }
    if (!r->world_view) {
        say(r->kind, r->summary, VERDICT_NOTHING);
        ui.tiles_known = 0;
        return;
    }
    free_places();
    for (size_t i = 0; i < r->row_count; i++) {
        char *copy = copy_of(r->rows[i].text);
        if (copy) add_note(copy);
        free(copy);
    }
    ui.inspecting = 1;
    ui.gallery = r->gallery;
    if (r->compared) ui.converted = 3;
    if (r->package_file) {
        ui.converted = ui.place_count && strncmp(ui.places[0].what, "File ", 5) == 0 ? 2 : 1;
        set(&ui.made, r->package_file);
    }
    set(&ui.details, r->details);
    refresh_list();
    set_detail(ui.details);
    say(r->kind, r->summary, ui.gallery ? VERDICT_NONE : ui.converted == 3 && !r->kept ? VERDICT_BAD : VERDICT_GOOD);
    if (ui.gallery && ui.view_count && !ui.system.touch) choose_row(0);
}

static void show_places(const char *json) {
    forget_report();
    free_places();
    for (int i = 0; i < 2; i++) set(&ui.shortcuts[i], NULL);
    ui.home = 1;
    static char lines[RECENT_MOST][4096];
    int recent = recent_read(lines);
    for (int i = 0; i < recent; i++) {
        FILE *there = NULL;
        char inside[4200];
        /* a folder or a file that is still there */
        snprintf(inside, sizeof(inside), "%s/.", lines[i]);
        if (ui.system.list(lines[i], NULL, NULL) == 0 || (there = fopen(lines[i], "rb")) != NULL) add_place("Recent", last_name(lines[i]), lines[i], NULL, NULL);
        if (there) fclose(there);
    }
    Report r;
    if (json && report_parse(json, &r) == 0) {
        for (size_t i = 0; i < r.row_count; i++) add_note(r.rows[i].text);
        report_free(&r);
    }
    /* what was opened before is known by its folder: its place says its name, and shows it */
    for (size_t i = 0; i < ui.place_count; i++) {
        if (strcmp(ui.places[i].what, "Recent") != 0) continue;
        for (size_t k = 0; k < ui.place_count; k++) {
            if (k == i || !ui.places[k].view || strcmp(ui.places[k].path, ui.places[i].path) != 0) continue;
            set(&ui.places[i].name, ui.places[k].name);
            set(&ui.places[i].view, ui.places[k].view);
            set(&ui.places[i].more, ui.places[k].more);
            break;
        }
    }
    refresh_list();
    ui.locked = ui.system.access && !ui.system.access(0);
    if (ui.locked) {
        say(T("Kebitx needs to read your files"), T("Allow it to find the packs and worlds on this phone. They stay on it: nothing is sent anywhere."), VERDICT_NONE);
        return;
    }
    if (ui.system.touch) {
        say(T("What do you want to check?"), T("Choose a folder or a file, or open a .mcpack, .mcaddon or .mcworld with Kebitx from any other app."), VERDICT_NONE);
        return;
    }
    say(T("What do you want to check?"),
        ui.place_count ? T("These are on this computer: double-click one, or press Enter. For anything else, type or paste a path, choose a folder or a file, or drop one on this window.")
                       : T("Nothing to check in the game's usual places. Type or paste a path, choose a folder or a file, or drop one on this window."),
        VERDICT_NONE);
}

/* ---------- the engine, on its own thread ---------- */

static int on_progress(const char *stage, unsigned done, unsigned total, void *user) {
    (void)user;
    Note *note = malloc(sizeof(Note));
    if (note) {
        *note = (Note){0, JOB_REPORT, copy_of(stage), done, total};
        ui.system.post(note);
    }
    return __atomic_load_n(&ui.cancel, __ATOMIC_SEQ_CST);
}

static void work(void *arg) {
    Job *job = arg;
    char *json = NULL;
    switch (job->kind) {
    case JOB_REPORT: json = ui.engine.report(job->path, on_progress, NULL); break;
    case JOB_WORLD: json = ui.engine.world(job->path, on_progress, NULL); break;
    case JOB_GALLERY: json = ui.engine.gallery(job->path, on_progress, NULL); break;
    case JOB_PLAN: json = job->other ? ui.engine.plan_of(job->path, job->other) : ui.engine.plan(job->path); break;
    case JOB_APPLY: json = ui.engine.apply(job->path, job->other); break;
    case JOB_UNDO: json = ui.engine.undo(job->path); break;
    case JOB_PLACES: json = ui.engine.places(); break;
    case JOB_PACKAGE: json = ui.engine.package(job->path, job->other); break;
    case JOB_CONVERT: json = ui.engine.convert(job->path, job->other, on_progress, NULL); break;
    case JOB_COMPARE: json = ui.engine.compare(job->path, job->other, on_progress, NULL); break;
    case JOB_BUILD: json = ui.engine.build(job->path, job->other); break;
    case JOB_WATCH: break;
    }
    Note *note = malloc(sizeof(Note));
    if (!note) abort(); /* nothing would ever end the wait */
    *note = (Note){1, job->kind, json, 0, 0};
    free(job->path);
    free(job->other);
    free(job);
    ui.system.post(note);
}

static void start_job(JobKind kind, const char *path, const char *other, const char *saying) {
    if (ui.busy || !path) return;
    Job *job = calloc(1, sizeof(Job));
    if (!job) return;
    *job = (Job){kind, copy_of(path), copy_of(other)};
    __atomic_store_n(&ui.cancel, 0, __ATOMIC_SEQ_CST);
    forget_report();
    say(saying, "", VERDICT_NONE);
    ui.busy = 1;
    ui.running = kind;
    ui.step = ui.steps = 0;
    if (ui.system.start(work, job) != 0) {
        free(job->path);
        free(job->other);
        free(job);
        ui.busy = 0;
        say(T("Could not start"), T("Nothing was changed."), VERDICT_NOTHING);
    }
}

static int can_stop(JobKind kind) { return kind == JOB_REPORT || kind == JOB_GALLERY || kind == JOB_WORLD || kind == JOB_CONVERT || kind == JOB_COMPARE; }

/* ---------- what the computer is doing ---------- */

static void watch_now(void *arg) {
    (void)arg;
    if (!ui.system.watch(&ui.watch.got)) ui.watch.got.cpu = -1;
    Note *note = malloc(sizeof(Note));
    if (!note) abort();
    *note = (Note){1, JOB_WATCH, NULL, 0, 0};
    ui.system.post(note);
}

/* Asks for the next reading when it is time. */
static void watch_on(void) {
    double now = seconds_now();
    if (!ui.watch.open || ui.watch.asked || (now - ui.watch.last < 0.95 && now >= ui.watch.last)) return;
    ui.watch.last = now;
    ui.watch.asked = 1;
    if (ui.system.start(watch_now, NULL) != 0) ui.watch.asked = 0;
}

static MonitorLook monitor_look(void) {
    int dark = (ui.c.back & 0xFF) < 128;
    MonitorLook look = {ui.scale, ui.narrow, ui.system.touch, ui.c.card, ui.c.line, ui.c.text, ui.c.dim, dark ? 0x8b86a0 : 0x77718c, {0}, ui.asking ? -1 : ui.mouse_x, ui.mouse_y, T};
    /* told apart with any kind of sight, on both grounds */
    look.each[WATCH_KEBITX] = dark ? 0x8b5cf6 : 0x7c3aed;
    look.each[WATCH_BEDROCK] = dark ? 0x10a674 : 0x0a8f63;
    look.each[WATCH_JAVA] = dark ? 0xd97706 : 0xc2700a;
    return look;
}

static void watch_say(void) {
    MonitorLook look = monitor_look();
    ui.watch.state = monitor_say(&look, ui.watch.head, sizeof(ui.watch.head), ui.watch.body, sizeof(ui.watch.body));
    ui.dirty = 1;
}

static void watch_open(int open) {
    if (open == ui.watch.open) return;
    ui.watch.open = open;
    ui.dirty = 1;
    if (!open) return;
    ui.focus = FOCUS_LIST;
    watch_say();
    watch_on();
}

/* What it says on top, and how that is: of what is seen. */
static const char *seen_header(void) { return ui.watch.open ? ui.watch.head : ui.header; }
static const char *seen_summary(void) { return ui.watch.open ? ui.watch.body : ui.summary; }
static Verdict seen_verdict(void) {
    if (!ui.watch.open) return ui.verdict;
    return ui.watch.state == MONITOR_FULL ? VERDICT_BAD : ui.watch.state == MONITOR_HIGH ? VERDICT_NOTHING : ui.watch.state == MONITOR_EASY ? VERDICT_GOOD : VERDICT_NONE;
}

void ui_note(void *arg) {
    Note *note = arg;
    if (note->kind == JOB_WATCH) {
        free(note);
        ui.watch.asked = 0;
        monitor_add(&ui.watch.got, seconds_now());
        if (ui.watch.open) watch_say();
        return;
    }
    ui.dirty = 1;
    if (!note->done) {
        if (ui.busy && note->text) {
            char a[16], b[16];
            ui.step = note->step;
            ui.steps = note->total;
            snprintf(a, sizeof(a), "%u", note->step + 1);
            snprintf(b, sizeof(b), "%u", note->total);
            char *line = filled(T("Step {0} of {1}: {2}"), 3, a, b, note->text);
            set(&ui.summary, line);
            free(line);
        }
        free(note->text);
        free(note);
        return;
    }
    char *json = note->text;
    ui.busy = 0;
    switch (note->kind) {
    case JOB_REPORT: show_analysis(json); break;
    case JOB_PLAN: show_plan(json); break;
    case JOB_APPLY: show_outcome(json, T("The repair gave no answer")); break;
    case JOB_UNDO: show_outcome(json, T("The undo gave no answer")); break;
    case JOB_PLACES: show_places(json); break;
    case JOB_PACKAGE: show_made(json, T("Could not create the package")); break;
    case JOB_BUILD: show_made(json, T("It could not be built")); break;
    case JOB_WORLD:
    case JOB_GALLERY:
    case JOB_CONVERT:
    case JOB_COMPARE: show_world(json); break;
    case JOB_WATCH: break;
    }
    if (json) ui.engine.string_free(json);
    free(note);
}

/* ---------- what each button does ---------- */

static void set_edit(Edit *e, const char *text) {
    snprintf(e->text, sizeof(e->text), "%s", text ? text : "");
    e->caret = e->anchor = strlen(e->text);
    ui.dirty = 1;
}

static void analyse_again(void) {
    set(&ui.fingerprint, NULL);
    start_job(JOB_REPORT, ui.path, NULL, T("Analysing..."));
}

static void go_home(void) {
    if (ui.busy) return;
    watch_open(0);
    forget_open();
    set(&ui.path, NULL);
    set(&ui.fingerprint, NULL);
    set(&ui.backup, NULL);
    set_edit(&ui.path_box, "");
    start_job(JOB_PLACES, "", NULL, T("Looking for Minecraft..."));
}

static void keyboard(int up) {
    if (ui.system.keyboard) ui.system.keyboard(up);
}

void ui_open(const char *path) {
    if (!ui.ready || ui.busy) return;
    watch_open(0);
    keyboard(0);
    if (!path) {
        go_home();
        return;
    }
    char *copy = copy_of(path); /* it may be a row about to go */
    free(ui.path);
    ui.path = copy;
    forget_open();
    set_edit(&ui.path_box, copy);
    /* another folder's backup is not undone from here */
    set(&ui.backup, NULL);
    ui.focus = FOCUS_LIST;
    analyse_again();
}

/* What is in the path box, without quotes nor the spaces around them. */
static void analyse_typed(void) {
    if (ui.busy) return;
    char text[4096];
    snprintf(text, sizeof(text), "%s", ui.path_box.text);
    char *start = text;
    while (*start == ' ' || *start == '"' || *start == '\'') start++;
    size_t n = strlen(start);
    while (n && (start[n - 1] == ' ' || start[n - 1] == '"' || start[n - 1] == '\'')) start[--n] = '\0';
    if (!n) return;
    char whole[4096];
    if (ui.system.whole && ui.system.whole(start, whole, sizeof(whole)) == 0) start = whole; /* a relative one means nothing tomorrow */
    if (ui.path && (strcmp(start, ui.path) == 0 || (ui.opened && strcmp(start, ui.opened) == 0))) analyse_again();
    else ui_open(start);
}

static void end_asking(void) {
    for (int i = 0; i < ui.item_count; i++) {
        set(&ui.items[i], NULL);
        set(&ui.values[i], NULL);
    }
    ui.item_count = 0;
    ui.asking = ASK_NOTHING;
    ui.dirty = 1;
}

static void ask(Asking what, const char *question, const char *body) {
    end_asking();
    ui.asking = what;
    ui.item = 0;
    ui.hot_item = -1;
    ui.hot_answer = 0;
    ui.on_no = what == ASK_TRUST; /* someone else's programs do not run by a stray Enter */
    set(&ui.question, question);
    set(&ui.body, body);
}

static const char *answer_label(int yes) {
    if (!yes) return ui.item_count ? T("Cancel") : T("No");
    return ui.asking == ASK_TOLD ? T("OK") : ui.item_count ? T("Choose") : T("Yes");
}

static void add_item(const char *label, const char *value) {
    if (ui.item_count >= ITEMS_MOST) return;
    ui.items[ui.item_count] = copy_of(label);
    ui.values[ui.item_count++] = copy_of(value);
}

static const char *target_label(const char *target) {
    if (strcmp(target, "development") == 0) return T("Put it in the game, to try it");
    if (strcmp(target, "mcaddon") == 0) return T("A file with everything (.mcaddon)");
    if (strcmp(target, "mcpack") == 0) return T("A file for each pack (.mcpack)");
    if (strcmp(target, "mcworld") == 0) return T("A world with the packs inside (.mcworld)");
    return T("Folders, beside the project");
}

static void start_build(const char *target) { start_job(JOB_BUILD, ui.path, target, T("Building the add-on...")); }
static void start_convert(const char *base) { start_job(JOB_CONVERT, ui.path, base, T("Converting...")); }

/* The question of a conversion, with the world it starts from, if there is one. */
static void ask_convert(const char *question, const char *body, const char *name, const char *base) {
    char *from = name ? filled(T("It starts from {0}, which is only read."), 1, name) : NULL;
    size_t room = strlen(body) + (from ? strlen(from) : 0) + 2;
    char *both = malloc(room);
    if (both) snprintf(both, room, from ? "%s\n%s" : "%s%s", body, from ? from : "");
    char *kept = copy_of(base);
    ask(ASK_CONVERT, question, both);
    free(ui.pending);
    ui.pending = kept;
    free(both);
    free(from);
}

static void convert_it(int asking) {
    char *json = ui.engine.convert_plan(ui.path);
    Report plan;
    int read = json ? report_parse(json, &plan) : -1;
    if (json) ui.engine.string_free(json);
    if (read != 0) {
        say(T("It could not be converted"), no_answer(), VERDICT_NOTHING);
        return;
    }
    if (plan.nothing) {
        if (asking) ask(ASK_TOLD, plan.kind, plan.summary);
        else say(plan.kind, plan.summary, VERDICT_NOTHING);
    } else if (plan.row_count == 0) {
        if (asking) ask_convert(plan.kind, plan.summary, NULL, NULL);
        else start_convert(NULL);
    } else {
        set(&ui.kept_header, plan.kind);
        set(&ui.kept_summary, plan.summary);
        ask(ASK_BASE, T("Which Bedrock world to start from? It is only read."), NULL);
        for (size_t i = 0; i < plan.row_count; i++) {
            char *name = strchr(plan.rows[i].text, '\t'), *path = name ? strchr(name + 1, '\t') : NULL;
            if (!path) continue;
            *path++ = '\0';
            add_item(name + 1, path);
        }
        if (!asking && ui.item_count) {
            char *first = copy_of(ui.values[0]);
            end_asking();
            start_convert(first);
            free(first);
        }
    }
    report_free(&plan);
}

static void build_now(int asking) {
    char all[128];
    snprintf(all, sizeof(all), "%s", ui.targets ? ui.targets : "");
    if (!asking) {
        all[strcspn(all, " ")] = '\0';
        start_build(all);
        return;
    }
    ask(ASK_TARGET, T("Build..."), NULL);
    for (char *word = all; *word;) {
        size_t n = strcspn(word, " ");
        char end = word[n];
        word[n] = '\0';
        add_item(target_label(word), word);
        word += n + (end ? 1 : 0);
    }
}

/* ---------- choosing a folder ---------- */

static void on_entry(void *to, const char *name, int is_folder) {
    (void)to;
    static const char *const endings[] = {".jar", ".zip", ".mcpack", ".mcaddon", ".mcworld", ".mctemplate"};
    const char *dot = strrchr(name, '.');
    int archive = 0;
    for (size_t i = 0; dot && i < sizeof(endings) / sizeof(endings[0]); i++) archive |= strlen(dot) == strlen(endings[i]) && has_text(dot, endings[i]);
    if (!is_folder && !(ui.browsing == BROWSE_FILE && archive)) return;
    /* hidden folders stay out, but the game's own is the one people look for */
    if (name[0] == '.' && strcmp(name, ".minecraft") != 0 && strcmp(name, ".local") != 0 && strcmp(name, ".var") != 0) return;
    add_place(is_folder ? "Folder" : "File", name, "", NULL, NULL);
}

static int by_name(const void *a, const void *b) {
    const Place *x = a, *y = b;
    int folders = strcmp(y->what, "Folder") == 0, mine = strcmp(x->what, "Folder") == 0;
    if (folders != mine) return folders - mine;
    const char *p = x->name, *q = y->name;
    while (*p && lower(*p) == lower(*q)) p++, q++;
    return (unsigned char)lower(*p) - (unsigned char)lower(*q);
}

static void browse_to(const char *folder) {
    char to[4096];
    snprintf(to, sizeof(to), "%s", folder);
    if (ui.system.list(to, NULL, NULL) != 0) {
        set_detail(T("That folder cannot be opened."));
        return;
    }
    snprintf(ui.folder, sizeof(ui.folder), "%s", to);
    free_places();
    ui.system.list(to, on_entry, NULL);
    if (ui.place_count) qsort(ui.places, ui.place_count, sizeof(Place), by_name);
    /* the way up, for who has no Backspace at hand */
    size_t n = strlen(ui.folder);
    if (n > 1 && !(n <= 3 && ui.folder[1] == ':')) {
        add_place("Folder", "..", "", NULL, NULL);
        Place up = ui.places[ui.place_count - 1];
        if (strcmp(up.name, "..") == 0) {
            memmove(ui.places + 1, ui.places, (ui.place_count - 1) * sizeof(Place));
            ui.places[0] = up;
        }
    }
    set(&ui.summary, ui.folder);
    refresh_list();
    set_detail(NULL);
}

static void browse_up(void) {
    size_t n = strlen(ui.folder);
    while (n > 1 && ui.folder[n - 1] != '/' && ui.folder[n - 1] != '\\') n--;
    while (n > 1 && (ui.folder[n - 1] == '/' || ui.folder[n - 1] == '\\') && ui.folder[n - 2] != ':') n--;
    char up[4096];
    snprintf(up, sizeof(up), "%.*s", (int)n, ui.folder);
    if (strcmp(up, ui.folder) != 0) browse_to(up);
}

static void browse(Browsing what, const char *title) {
    watch_open(0);
    char *path = copy_of(ui.path);
    /* what was open is analysed again if nothing is chosen: the list is needed here */
    forget_report();
    ui.browsing = what;
    say(title, "", VERDICT_NONE);
    char from[4096];
    const char *start = ui.folder[0] ? ui.folder : ui.shortcuts[0] ? ui.shortcuts[0] : ui.system.home;
    snprintf(from, sizeof(from), "%s", start && *start ? start : "/");
    ui.folder[0] = '\0';
    browse_to(from);
    if (!ui.folder[0]) browse_to(ui.system.home ? ui.system.home : "/");
    ui.focus = FOCUS_LIST;
    free(path);
}

/* With the system's own dialog where there is one; and where not, in this window. */
static void choose_where(Browsing what, const char *title) {
    static char path[4096];
    const PickKind kinds[] = {PICK_FOLDER, PICK_FOLDER, PICK_FILE, PICK_FOLDER, PICK_SAVE};
    const char *accept = what == BROWSE_BEFORE ? T("Compare") : T("Analyse");
    int got = !ui.system.pick ? -1 : ui.system.pick(kinds[what], title, accept, ui.path ? last_name(ui.path) : "", what == BROWSE_PACKAGE ? ui.pending : NULL, (const char *const *)ui.shortcuts, path, sizeof(path));
    ui.dirty = 1;
    if (got < 0) browse(what, title);
    if (got <= 0) return;
    if (what == BROWSE_BEFORE) start_job(JOB_COMPARE, ui.path, path, T("Comparing..."));
    else if (what == BROWSE_PACKAGE) start_job(JOB_PACKAGE, ui.path, path, T("Creating the package..."));
    else ui_open(path);
}

static void leave_browsing(void) {
    forget_report();
    if (ui.path) analyse_again();
    else go_home();
}

/* The file a package goes to, in the folder chosen: never over one that is there. */
static void package_into(const char *folder) {
    const char *extension = ui.pending ? ui.pending : "mcpack";
    char name[512], file[5000];
    snprintf(name, sizeof(name), "%s", last_name(ui.path));
    name[strcspn(name, "/\\")] = '\0';
    for (int n = 1; n < 1000; n++) {
        if (n == 1) snprintf(file, sizeof(file), "%s/%s.%s", folder, name, extension);
        else snprintf(file, sizeof(file), "%s/%s %d.%s", folder, name, n, extension);
        FILE *there = fopen(file, "rb");
        if (!there) break;
        fclose(there);
    }
    start_job(JOB_PACKAGE, ui.path, file, T("Creating the package..."));
}

static void use_folder(const char *folder) {
    char chosen[4096];
    snprintf(chosen, sizeof(chosen), "%s", folder);
    Browsing what = ui.browsing;
    forget_report();
    if (what == BROWSE_BEFORE) start_job(JOB_COMPARE, ui.path, chosen, T("Comparing..."));
    else if (what == BROWSE_PACKAGE) package_into(chosen);
    else ui_open(chosen);
}

static void copy_report(void) {
    size_t room = 64;
    const char *parts[] = {ui.path, ui.header, ui.report.summary};
    for (int i = 0; i < 3; i++) room += parts[i] ? strlen(parts[i]) + 2 : 0;
    const Report *r = &ui.report;
    for (size_t i = 0; i < r->row_count; i++) room += strlen(r->rows[i].text) + 64;
    char *all = malloc(room);
    if (!all) return;
    size_t at = 0;
    for (int i = 0; i < 3; i++)
        if (parts[i]) at += (size_t)snprintf(all + at, room - at, "%s\n", parts[i]);
    for (size_t i = 0; i < r->row_count && at < room; i++) at += (size_t)snprintf(all + at, room - at, "%s: %s\n", T(r->rows[i].is_problem ? ui.row_label : r->rows[i].is_look ? "Looks wrong" : r->rows[i].is_dead ? "Does nothing" : "Note"), r->rows[i].text);
    ui.system.copy(all);
    ui.copied = 1;
    free(all);
}

static void apply_language(const char *code) {
    if (!ui.engine.set_language || !ui.engine.set_language(code)) return;
    snprintf(ui.language, sizeof(ui.language), "%s", code);
}

static void apply_theme(const char *theme) {
    int follows = strcmp(theme, "system") == 0 && ui.system.dark;
    snprintf(ui.theme, sizeof(ui.theme), "%s", follows ? "system" : strcmp(theme, "light") == 0 ? "light" : "dark");
    ui.c = (follows ? ui.system.dark() : strcmp(ui.theme, "light") != 0) ? night : day;
    ui.dirty = 1;
}

static void answer(int yes) {
    Asking what = ui.asking;
    char *value = yes && ui.item_count ? copy_of(ui.values[ui.item]) : NULL, *name = value ? copy_of(ui.items[ui.item]) : NULL;
    end_asking();
    if (!yes) return;
    switch (what) {
    case ASK_APPLY: {
        char *fingerprint = ui.fingerprint;
        ui.fingerprint = NULL;
        start_job(JOB_APPLY, ui.path, fingerprint, T("Repairing..."));
        free(fingerprint);
        break;
    }
    case ASK_UNDO: {
        char *backup = ui.backup;
        ui.backup = NULL;
        set(&ui.fingerprint, NULL);
        start_job(JOB_UNDO, backup, NULL, T("Undoing the repair..."));
        free(backup);
        break;
    }
    case ASK_BASE:
        if (value) ask_convert(ui.kept_header, ui.kept_summary ? ui.kept_summary : "", name, value);
        break;
    case ASK_CONVERT: start_convert(ui.pending); break;
    case ASK_TARGET:
        if (!value) break;
        if (ui.commands) {
            ask(ASK_TRUST, T("To build it, this project runs these programs. Do you trust it?"), ui.commands);
            set(&ui.pending, value);
        } else {
            start_build(value);
        }
        break;
    case ASK_TRUST: start_build(ui.pending); break;
    case ASK_PACKAGE: choose_where(BROWSE_PACKAGE, T("Save the package")); break;
    case ASK_CLOSE: ui.closing = 2; break;
    case ASK_LANGUAGE:
        if (!value) break;
        apply_language(value);
        save_text("language", value);
        if (ui.path) analyse_again();
        else go_home();
        break;
    case ASK_MOVES:
        if (value && ui.stage.open) play_move(atoi(value));
        break;
    case ASK_SAYS:
        if (value && ui.stage.open) say_other(atoi(value));
        break;
    case ASK_TOLD:
    case ASK_NOTHING: break;
    }
    free(value);
    free(name);
}

/* What it can be packed into. A file that was opened and repaired goes back to one: that comes next. */
static int repaired_file(void) { return ui.has_report && ui.report.kept && ui.opened && ui.package && ui.backup; }
static const char *package_kind(void) { return !ui.has_report ? NULL : repaired_file() ? ui.package : ui.report.package; }

/* The repairs of the finding that is chosen; "" when there are none, or they are already in a preview. */
static const char *chosen_repairs(void) {
    if (ui.busy || ui.fingerprint || !use_causes() || ui.chosen < 0 || (size_t)ui.chosen >= ui.view_count) return "";
    const char *keys = ui.causes[ui.view[ui.chosen]].repairs;
    return keys ? keys : "";
}

static int has_button(int b) {
    int report = ui.has_report && !ui.home;
    if (ui.watch.open) return b == B_BACK && (ui.busy || ui.browsing || !ui.home); /* to what was open */
    if (ui.browsing) return b == B_USE ? ui.browsing != BROWSE_FILE : b == B_BACK;
    if (b == B_BACK) return ui.ready && !ui.busy && (ui.inspecting || ui.fingerprint || ui.outcome) && ui.path && !ui.made; /* to the report it comes from */
    if (b == B_USE || !ui.ready) return 0;
    if (b == B_ACCESS) return ui.home && ui.locked && !ui.busy;
    if (b == B_CANCEL) return ui.busy && can_stop(ui.running);
    if (ui.busy) return 0;
    switch (b) {
    case B_PREVIEW: return report && ui.path && !ui.inspecting && !ui.fingerprint && !ui.report.nothing && (ui.report.repairable < 0 ? ui.verdict == VERDICT_BAD : ui.report.repairable);
    case B_APPLY: return ui.fingerprint != NULL;
    case B_UNDO: return ui.backup != NULL;
    case B_SHOW:
        /* a copy in the app's own folder, where no other app on a phone can look */
        if (ui.system.touch && ui.opened && !ui.made) return 0;
        return ui.path != NULL || (ui.home && ui.chosen >= 0);
    case B_COPY: return report && ui.report.row_count > 0;
    case B_PACKAGE: return report && ui.path && package_kind();
    case B_WORLD: return ui.path && ui.can_inspect && (!ui.inspecting || ui.converted);
    case B_CONVERT: return ui.path && ui.can_convert;
    case B_COMPARE: return ui.path && ui.can_compare;
    case B_GALLERY: return ui.path && ui.can_look && !ui.gallery;
    case B_BUILD: return ui.path && ui.targets;
    default: return 0;
    }
}

static int is_primary(int b) {
    if (b == B_USE || b == B_ACCESS) return 1;
    if (b == B_SHOW) return ui.made != NULL;
    if (b == B_BUILD) return ui.targets != NULL && !ui.made;
    if (ui.made) return 0;
    if (b == B_PACKAGE) return repaired_file();
    if (b == B_WORLD) return ui.has_report && ui.report.nothing && !ui.targets;
    return b == B_APPLY || b == B_PREVIEW;
}

static const char *button_label(int b) {
    switch (b) {
    case B_HOME: return T("Home");
    case B_FOLDER: return T("Open folder...");
    case B_FILE: return T("Open file...");
    case B_MONITOR: return T("Performance");
    case B_SPAN: return "2 min";
    case B_SPAN + 1: return "10 min";
    case B_SPAN + 2: return "1 h";
    case B_ANALYSE: return T("Analyse");
    case B_GROUP: return ui.by_cause ? T("Show all findings") : T("Group by cause");
    case B_THEME: return strcmp(ui.theme, "light") == 0 ? T("Light") : strcmp(ui.theme, "system") == 0 ? T("System") : T("Dark");
    case B_PREVIEW: return T("Preview repair");
    case B_APPLY: return T("Apply repair...");
    case B_UNDO: return T("Undo repair...");
    case B_SHOW: return T("Show folder");
    case B_COPY: return ui.copied ? T("Copied") : T("Copy report");
    case B_PACKAGE: return T("Package...");
    case B_WORLD: return T("Inspect world");
    case B_CONVERT: return T("Convert");
    case B_COMPARE: return T("Compare...");
    case B_GALLERY: return T("Models and textures");
    case B_SOLID: return "3D";
    case B_FLAT: return "2D";
    case B_BEFORE: return T("Before");
    case B_AFTER: return T("Repaired");
    case B_FIX: return T("Repair this");
    case B_PLAY: return ui.stage.playing ? T("Pause") : T("Play");
    case B_GRID: return ui.grid ? T("Show as a list") : T("Show as pictures");
    case B_MOVES: return ui.stage.now >= 0 ? ui.stage.moves[ui.stage.now].name : T("At rest");
    case B_BUILD: return T("Build...");
    case B_CANCEL: return T("Cancel");
    case B_USE: return T("Use this folder");
    case B_BACK: return T("Back");
    case B_ACCESS: return T("Allow access");
    default: return "";
    }
}

static Icon button_icon(int b) {
    static const Icon icons[BUTTONS] = {ICON_HOME, ICON_FOLDER, ICON_FILE, ICON_PULSE, ICON_GLOBE, ICON_SUN,     ICON_PLAY,   ICON_CUBE, ICON_IMAGE, ICON_EYE, ICON_CHECK, ICON_WRENCH, ICON_PLAY, ICON_LIST, ICON_GRID, ICON_LIST, ICON_CLOCK, ICON_CLOCK, ICON_CLOCK, ICON_WRENCH, ICON_CHECK, ICON_UNDO,
                                        ICON_FOLDER, ICON_COPY, ICON_BOX,   ICON_GLOBE, ICON_SWAP,    ICON_COLUMNS, ICON_CUBE, ICON_HAMMER, ICON_CROSS, ICON_CHECK,  ICON_BACK, ICON_CHECK};
    return icons[b];
}

static void press(int b) {
    ui.dirty = 1;
    if (b == B_MONITOR) {
        watch_open(1);
        return;
    }
    if (b >= B_SPAN && b <= B_SPAN_LAST) {
        monitor_span(b - B_SPAN);
        return;
    }
    if (b == B_BACK && ui.watch.open) {
        watch_open(0);
        return;
    }
    if (b == B_LANGUAGE) {
        if (ui.busy || !ui.engine.languages) return;
        ask(ASK_LANGUAGE, T("Language"), NULL);
        for (const char *line = ui.engine.languages(); *line;) {
            size_t n = strcspn(line, "\n"), code = strcspn(line, "\t");
            char name[64], value[16];
            if (code < n) {
                snprintf(value, sizeof(value), "%.*s", (int)code, line);
                snprintf(name, sizeof(name), "%.*s", (int)(n - code - 1), line + code + 1);
                add_item(name, value);
                if (strcmp(value, ui.language) == 0) ui.item = ui.item_count - 1;
            }
            line += n + (line[n] ? 1 : 0);
        }
        return;
    }
    if (b == B_THEME) {
        apply_theme(strcmp(ui.theme, "dark") == 0 ? "light" : strcmp(ui.theme, "light") == 0 && ui.system.dark ? "system" : "dark");
        save_text("theme", ui.theme);
        return;
    }
    if (b == B_CANCEL) {
        __atomic_store_n(&ui.cancel, 1, __ATOMIC_SEQ_CST);
        set(&ui.header, T("Cancelling..."));
        return;
    }
    if (ui.busy || !ui.ready) return;
    switch (b) {
    case B_HOME: go_home(); break;
    case B_FOLDER: choose_where(BROWSE_FOLDER, T("Choose a pack, a world or a mods folder")); break;
    case B_FILE: choose_where(BROWSE_FILE, T("Choose a mod or a pack")); break;
    case B_ANALYSE: analyse_typed(); break;
    case B_GROUP:
        ui.by_cause = !ui.by_cause;
        refresh_list();
        set_detail(NULL);
        break;
    case B_PREVIEW:
        set(&ui.fingerprint, NULL);
        start_job(JOB_PLAN, ui.path, NULL, T("Planning the repair..."));
        break;
    case B_APPLY:
        ask(ASK_APPLY, T("Apply the changes in the preview?"), T("Every file is backed up first. The folder is analysed again, and the result stays only if it is strictly better."));
        break;
    case B_UNDO:
        ask(ASK_UNDO, T("Undo the repair?"), T("Every file it changed goes back to how it was before, including any change made to those files since."));
        break;
    case B_SHOW:
        if (ui.home && ui.chosen >= 0 && (size_t)ui.chosen < ui.view_count) ui.system.show(ui.places[ui.view[ui.chosen]].path);
        else ui.system.show(ui.made ? ui.made : ui.path);
        break;
    case B_COPY: copy_report(); break;
    case B_PACKAGE:
        set(&ui.pending, package_kind());
        if (ui.report.broken > 0) {
            char number[32];
            snprintf(number, sizeof(number), "%ld", ui.report.broken);
            char *question = ui.report.broken == 1 ? copy_of(T("It has 1 problem. Package it anyway?")) : filled(T("It has {0} problems. Package it anyway?"), 1, number);
            ask(ASK_PACKAGE, question, T("Whoever installs it will have them too."));
            free(question);
        } else {
            choose_where(BROWSE_PACKAGE, T("Save the package"));
        }
        break;
    case B_WORLD: start_job(JOB_WORLD, ui.path, NULL, T("Reading the world...")); break;
    case B_CONVERT: convert_it(1); break;
    case B_COMPARE: choose_where(BROWSE_BEFORE, T("Choose the version from before")); break;
    case B_BUILD: build_now(1); break;
    case B_USE: use_folder(ui.folder); break;
    case B_GALLERY: start_job(JOB_GALLERY, ui.path, NULL, T("Looking for models and textures")); break;
    case B_SOLID:
    case B_FLAT:
        ui.stage.flat = b == B_FLAT;
        ui.stage.stale = 1;
        break;
    case B_BEFORE:
    case B_AFTER: see_after(b == B_AFTER); break;
    case B_FIX: {
        char *keys = copy_of(chosen_repairs());
        set(&ui.fingerprint, NULL);
        if (keys && *keys) start_job(JOB_PLAN, ui.path, keys, T("Planning the repair..."));
        free(keys);
        break;
    }
    case B_PLAY:
        if (ui.stage.playing) {
            play(0);
        } else if (ui.stage.now < 0 && ui.stage.move_count && !ui.stage.flickers) {
            play_move(best_move());
        } else {
            double length = ui.stage.now >= 0 ? ui.stage.moves[ui.stage.now].length : 0;
            if (length > 0 && !ui.stage.moves[ui.stage.now].repeats && ui.stage.time >= length) ui.stage.time = 0;
            play(1);
        }
        break;
    case B_GRID:
        ui.grid = !ui.grid;
        ui.top = ui.slide = 0;
        save_text("gallery", ui.grid ? "pictures" : "list");
        if (ui.chosen >= 0) show_chosen();
        break;
    case B_MOVES:
        ask(ASK_MOVES, T("Animations"), NULL);
        add_item(T("At rest"), "-1");
        for (int i = 0; i < ui.stage.move_count; i++) {
            char number[16];
            snprintf(number, sizeof(number), "%d", i);
            add_item(ui.stage.moves[i].name, number);
        }
        ui.item = ui.stage.now + 1 < ui.item_count ? ui.stage.now + 1 : 0;
        break;
    case B_BACK:
        if (ui.browsing) leave_browsing();
        else analyse_again();
        break;
    case B_ACCESS: ui.system.access(1); break;
    default: break;
    }
}

/* ---------- the list, chosen from ---------- */

static int px(int design) { return (int)((float)design * ui.scale + 0.5f); }
/* Pictures in as many columns as fit; or a row for each. */
static int as_pictures(void) { return ui.gallery && ui.grid && !ui.browsing && !ui.busy; }
static int columns(void) {
    int n = as_pictures() ? (ui.rows.w - px(14)) / px(ui.narrow ? 104 : 124) : 1;
    return n > 0 ? n : 1;
}
static int cell_wide(void) { return (ui.rows.w - px(14)) / columns(); }
/* Rows of rows. */
static long line_total(void) { return ((long)ui.view_count + columns() - 1) / columns(); }
static int row_height(void) {
    if (as_pictures()) return cell_wide() + px(34) > px(60) ? cell_wide() + px(34) : px(60);
    return px(ui.browsing ? (ui.system.touch ? 48 : 38) : ui.home || ui.narrow ? 58 : ui.system.touch ? 48 : 40);
}
/* Where a row is; what is above the list has a lower Y. */
static Rect row_rect(long row) {
    int n = columns(), high = row_height();
    Rect r = {ui.rows.x, ui.rows.y + (int)(row / n - ui.top) * high - ui.slide, ui.rows.w, high};
    if (as_pictures()) r.x += px(4) + (int)(row % n) * cell_wide(), r.w = cell_wide();
    return r;
}
/* Anything a finger has to find is larger. */
static int tall_of(int design) { return px(ui.system.touch && design < 44 ? 44 : design); }
static long rows_shown(void) {
    long n = ui.rows.h / row_height();
    return n > 0 ? n : 1;
}

static void clamp_top(void) {
    long all = line_total() * row_height(), at = ui.top * row_height() + ui.slide, highest = all - ui.rows.h;
    if (!ui.slide) highest = (line_total() - rows_shown()) * row_height(); /* row by row, as a wheel goes */
    if (at >= highest) at = highest, ui.finger.speed = ui.finger.detail ? ui.finger.speed : 0;
    if (at < 0) at = 0;
    ui.top = at / row_height();
    ui.slide = (int)(at % row_height());
}

/* Scrolls to what is chosen. */
static void show_chosen(void) {
    long line = ui.chosen / columns();
    if (line <= ui.top) ui.top = line, ui.slide = 0;
    if (line >= ui.top + rows_shown()) ui.top = line - rows_shown() + 1, ui.slide = 0;
}

static void choose_row(long row) {
    if (!ui.view_count) return;
    if (row < 0) row = 0;
    if (row >= (long)ui.view_count) row = (long)ui.view_count - 1;
    ui.chosen = row;
    show_chosen();
    size_t i = ui.view[row];
    if (place_rows() && !ui.inspecting) {
        set_detail(NULL); /* its row says it all */
        return;
    }
    /* see draw_detail for what starts each line */
    const char *title = row_text(i), *fix = "", *label = "", *rest = "", *amount = "";
    size_t title_n = strlen(title), fix_n = 0;
    if (ui.inspecting) {
        amount = ui.places[i].path;
        rest = ui.places[i].more ? ui.places[i].more : ui.details ? ui.details : "";
    } else if (use_causes()) {
        const Cause *cause = &ui.causes[i];
        if (cause->what) title = cause->what, title_n = strlen(title);
        fix = cause->fix ? cause->fix : "";
        fix_n = strlen(fix);
        rest = cause->places ? cause->places : "";
        label = *rest ? T("Affects:") : "";
    }
    if (ui.inspecting ? ui.converted == 3 && row_tile(i) < 3 : !fix_n) {
        /* what is wrong, and then in brackets how to fix it */
        const char *open = strstr(title, " (");
        if (open && title_n && title[title_n - 1] == ')') {
            fix = open + 2;
            fix_n = title_n - (size_t)(open - title) - 3;
            title_n = (size_t)(open - title);
        }
    }
    size_t room = title_n + strlen(amount) + fix_n + strlen(label) + strlen(rest) + 16;
    char *text = malloc(room);
    if (!text) return;
    size_t at = (size_t)snprintf(text, room, *amount ? "\x01%.*s: %s" : "\x01%.*s%s", (int)title_n, title, amount);
    if (fix_n) at += (size_t)snprintf(text + at, room - at, "\n\x03%.*s", (int)fix_n, fix);
    if (*label) at += (size_t)snprintf(text + at, room - at, "\n\x02%s", label);
    if (*rest) snprintf(text + at, room - at, "\n%s", rest);
    set_detail(text);
    free(text);
    see(place_rows() ? ui.places[i].view : use_causes() ? ui.causes[i].view : NULL, use_causes() ? ui.causes[i].repairs : NULL);
}

static void activate_row(long row) {
    if (row < 0 || (size_t)row >= ui.view_count || ui.busy) return;
    const Place *p = place_rows() ? &ui.places[ui.view[row]] : NULL;
    if (ui.browsing && p) {
        char to[8300];
        size_t n = strlen(ui.folder);
        snprintf(to, sizeof(to), n && (ui.folder[n - 1] == '/' || ui.folder[n - 1] == '\\') ? "%s%s" : "%s/%s", ui.folder, p->name);
        if (strcmp(p->name, "..") == 0) browse_up();
        else if (strcmp(p->what, "Folder") == 0) browse_to(to);
        else use_folder(to);
    } else if (ui.home && p) {
        ui_open(p->path);
    }
}

/* ---------- where everything is ---------- */

static const char *button_tip(int b) {
    switch (b) {
    case B_FIX:
    case B_PREVIEW: return T("See what a repair would change. Nothing is written.");
    case B_APPLY: return T("Backs up every file first, and keeps the result only if it is strictly better.");
    case B_UNDO: return T("Puts back every file the repair changed.");
    case B_SHOW: return T("Opens it in the file explorer.");
    case B_COPY: return T("Copies the whole report, to paste anywhere.");
    case B_PACKAGE: return T("Puts everything in one file, ready to open in Minecraft.");
    case B_WORLD: return T("Reads everything saved in this world. Nothing is written.");
    case B_CONVERT: return T("Makes a copy for the other edition of the game. This one is not touched.");
    case B_COMPARE: return T("Says what changed since a copy from before, and what works no more. Nothing is written.");
    case B_MOVES: return T("Animations");
    case B_MONITOR: return T("What this computer, Minecraft and Kebitx are using right now.");
    case B_GALLERY: return T("Shows each model in 3D and each texture, pixel by pixel.");
    case B_BUILD: return T("Checks it, and puts it in the game or in a file to share.");
    default: return "";
    }
}

static int button_width(int b) {
    if (!ui.narrow && ui.compact && b >= B_SHOW && b <= B_PACKAGE) return px(40);
    const char *label = button_label(b);
    return text_width(FACE_REGULAR, px(14), label, strlen(label)) + px(50);
}

static long lines_of(Canvas *c, Face face, int size, uint32_t color, Rect r, const char *text, long from);

/* How many lines a text takes in that width, up to a limit. */
static int line_count(Face face, int size, int wide, const char *text, int most) {
    int n = (int)lines_of(NULL, face, size, 0, (Rect){0, 0, wide, 0}, text, 0);
    return n > most ? most : n;
}

static void button(int b, Rect r) {
    ui.buttons[b] = r;
    ui.shown[b] = 1;
}

/* What the bar has now, what comes next first. */
static int bar_order(int order[BUTTONS]) {
    int count = 0;
    for (int turn = 1; turn >= 0; turn--)
        for (int b = B_PREVIEW; b < BUTTONS; b++)
            if (has_button(b) && is_primary(b) == turn) order[count++] = b;
    return count;
}

/* With nothing to list, what can be done with it takes the place of the list, and says what it does. */
static int wants_cards(void) { return !ui.watch.open && ui.path && !ui.busy && !ui.browsing && !ui.home && row_total() == 0 && !(ui.detail && *ui.detail); }

/* The first screen says it on the ground; what was analysed, on a card with its verdict. */
static int hero_flat(void) { return ui.home && !ui.busy && !ui.watch.open; }
static int hero_bar(void) { return ui.busy && !ui.watch.open; } /* how far it goes */
static int hero_pad(void) { return hero_flat() ? 0 : px(ui.narrow ? 14 : 20); }
static int hero_head_size(void) { return px(ui.narrow ? (hero_flat() ? 21 : 18) : hero_flat() ? 25 : 20); }
static int hero_body_size(void) { return px(ui.narrow ? 13 : 14); }
static int hero_badge(void) { return px(ui.narrow ? 34 : 40); }

/* How tall the words on top are. */
static int hero_text(int wide) {
    int room = wide - hero_pad() * 2 - (hero_flat() ? 0 : hero_badge() + px(14));
    ui.hero_head = line_count(FACE_BOLD, hero_head_size(), room, seen_header(), 2);
    if (ui.hero_head < 1) ui.hero_head = 1;
    ui.hero_body = line_count(FACE_REGULAR, hero_body_size(), room, seen_summary(), ui.narrow ? 4 : 3);
    if (hero_bar() && ui.hero_body < 1) ui.hero_body = 1; /* it does not jump when the first step comes */
    int high = ui.hero_head * (text_height(hero_head_size()) + px(2)) + ui.hero_body * (text_height(hero_body_size()) + px(2)) + (ui.hero_body ? px(2) : 0);
    return !hero_flat() && high < hero_badge() ? hero_badge() : high;
}

static int chip_width(int i) {
    char number[32];
    snprintf(number, sizeof(number), "%zu", ui.tile_counts[i]);
    const char *label = tile_label(i);
    return text_width(FACE_BOLD, px(14), number, strlen(number)) + text_width(FACE_REGULAR, px(13), label, strlen(label)) + px(34);
}

/* How much of each kind, those there are: each narrows the list. Returns where they end, and leaves
 * in `y` the row of the last. */
static int place_chips(int x, int *y, int wide, int high) {
    int at = x, kinds = 0;
    for (int i = 1; i < TILES; i++) kinds += ui.tile_counts[i] > 0;
    if (!ui.tiles_known || !ui.tile_counts[0] || (!kinds && !ui.home)) return x;
    for (int i = 0; i < TILES; i++) {
        if (!ui.tile_counts[i]) continue;
        int w = chip_width(i);
        if (at > x && at + w > x + wide) at = x, *y += high + px(6);
        ui.tiles[i] = (Rect){at, *y, w > wide ? wide : w, high};
        at += w + px(6);
    }
    return at;
}

/* The cards of what can be done, in as many columns as fit. Returns 0 if they do not. */
static int place_cards(int x, int y, int wide, int bottom) {
    int order[BUTTONS], count = bar_order(order), columns = wide >= px(620) ? 2 : 1, gap = px(ui.narrow ? 8 : 12);
    int w = (wide - gap * (columns - 1)) / columns, h = px(ui.narrow ? 72 : 88);
    if (!count || ((count + columns - 1) / columns) * (h + gap) - gap > bottom - y) return 0;
    for (int i = 0; i < count; i++) button(order[i], (Rect){x + (i % columns) * (w + gap), y + (i / columns) * (h + gap), w, h});
    return 1;
}

static int detail_size(void) { return px(ui.narrow ? 13 : 14); }
static int detail_line(void) { return text_height(detail_size()) + px(2); }

/* The list, and what is chosen in it beside it, or under it if it is not wide. */
static void place_list(int x, int y, int wide, int bottom) {
    int gap = px(ui.narrow ? 8 : 12), high = bottom - y;
    if (high < 0) high = 0;
    ui.list = (Rect){x, y, wide, high};
    if (ui.detail && *ui.detail && !ui.home) {
        int lying = ui.narrow && ui.stage.open && wide > high * 2; /* a phone on its side */
        if ((!ui.narrow && wide >= px(780)) || lying) {
            int side = wide * (ui.stage.open ? 44 : 36) / 100, most = px(ui.stage.open ? 640 : 460);
            if (side > most) side = most;
            ui.detail_rect = (Rect){x + wide - side, y, side, high};
            ui.list.w = wide - side - gap;
        } else if (high > px(150)) {
            int lines = line_count(FACE_REGULAR, detail_size(), wide - px(32), ui.detail, 40), tall = lines * detail_line() + px(26);
            if (tall > high / 2) tall = high / 2;
            if (ui.stage.open) tall = high * (has_time() ? 76 : 66) / 100;
            ui.detail_rect = (Rect){x, bottom - tall, wide, tall};
            ui.list.h = high - tall - gap;
        }
    }
    int fix = ui.detail_rect.h && *chosen_repairs() ? tall_of(ui.system.touch ? 46 : 38) : 0;
    if (fix) {
        /* the last of what is said of it: what can be done */
        Rect d = ui.detail_rect;
        ui.fix_rect = (Rect){d.x + px(6), d.y + d.h - fix - px(10), d.w - px(12), fix + px(10)};
        button(B_FIX, (Rect){d.x + px(12), d.y + d.h - fix - px(10), d.w - px(24), fix});
    }
    if (ui.stage.open && ui.detail_rect.h) {
        Rect d = ui.detail_rect;
        d.h -= ui.fix_rect.h;
        /* with little room, what is seen takes it all */
        int tall = d.h < px(230) ? d.h - px(12) : d.h * (ui.narrow && has_time() ? 74 : 62) / 100, one_ = tall_of(ui.system.touch ? 42 : 34), moves = has_time() ? one_ + px(22) : 0;
        if (moves) {
            /* its time, and under it what plays */
            int x_ = d.x + px(12), y_ = d.y + px(6) + tall - moves, wide_ = d.w - px(24);
            ui.moves_rect = (Rect){d.x + px(6), y_, d.w - px(12), moves};
            ui.time_rect = (Rect){x_, y_, wide_, px(18)};
            button(B_PLAY, (Rect){x_, y_ + px(18), one_ + px(6), one_});
            int time_w = px(ui.system.touch ? 96 : 92);
            if (ui.stage.move_count) button(B_MOVES, (Rect){x_ + one_ + px(14), y_ + px(18), wide_ - one_ - px(14) - time_w, one_});
            tall -= moves;
        }
        ui.view_rect = (Rect){d.x + px(6), d.y + px(6), d.w - px(12), tall};
        if (ui.stage.what == 3) {
            int one = px(ui.system.touch ? 52 : 44), high_ = tall_of(30);
            button(B_FLAT, (Rect){d.x + d.w - one - px(12), d.y + px(12), one, high_});
            button(B_SOLID, (Rect){d.x + d.w - one * 2 - px(16), d.y + px(12), one, high_});
        }
        if (ui.stage.other) {
            int high_ = tall_of(30), at = d.x + px(12);
            for (int b = B_BEFORE; b <= B_AFTER; b++) {
                int one = text_width(FACE_BOLD, px(13), button_label(b), strlen(button_label(b))) + px(22);
                button(b, (Rect){at, d.y + px(12), one, high_});
                at += one + px(4);
            }
        }
    }
    ui.rows = (Rect){ui.list.x + 1, ui.list.y + px(5), ui.list.w - 2, ui.list.h - px(10)};
    if (ui.rows.h < 0) ui.rows.h = 0;
}

/* The last of what is always there, above the language: not every system tells what it is doing. */
static int nav_last(void) { return ui.system.watch ? B_MONITOR : B_FILE; }

/* How much time is seen, up to `end`. */
static int place_spans(int end, int y, int high) {
    int one = px(64);
    for (int i = 0; i < MONITOR_SPANS; i++) button(B_SPAN + i, (Rect){end - (one + px(4)) * (MONITOR_SPANS - i) + px(4), y, one, high});
    return (one + px(4)) * MONITOR_SPANS;
}

/* A phone: one column, what is open on top, and what it can do at the bottom. */
static void layout_narrow(void) {
    Rect a = ui.area;
    int m = px(12), gap = px(10), x = a.x + m, wide = a.w - m * 2, y = a.y, finger = px(44);
    int low = a.h < px(480); /* with the keyboard up, or lying on its side */
    button(B_THEME, (Rect){a.x + a.w - px(4) - finger, y + px(4), finger, finger});
    button(B_LANGUAGE, (Rect){a.x + a.w - px(4) - finger * 2, y + px(4), finger, finger});
    y += px(64);

    int nav = px(58), bottom = a.y + a.h, navs = nav_last() - B_HOME + 1;
    if (!low) {
        bottom -= nav;
        for (int i = B_HOME; i <= nav_last(); i++) button(i, (Rect){a.x + (i - B_HOME) * (a.w / navs), bottom, a.w / navs, nav});
    } else {
        for (int i = B_HOME; i <= nav_last(); i++) button(i, (Rect){a.x + a.w - px(4) - finger * (2 + navs - i + B_HOME), a.y + px(4), finger, finger});
    }
    ui.hero = (Rect){x, y, wide, 0};
    if (!low && !(ui.stage.open && (ui.gallery || ui.stage.other))) { /* what is seen takes its room */
        ui.hero.h = hero_text(wide) + hero_pad() * 2 + (hero_bar() ? px(8) : 0);
        y += ui.hero.h + gap + (hero_flat() ? px(4) : 0);
    }
    if (ui.watch.open) {
        place_spans(x + wide, y, px(36));
        if (has_button(B_BACK)) button(B_BACK, (Rect){x, y, button_width(B_BACK), px(36)});
        y += px(36) + gap;
        ui.watch.at = (Rect){x, y, wide, bottom - gap - y};
        return;
    }
    if (ui.home && !ui.locked && (!low || ui.focus == FOCUS_PATH)) {
        ui.path_rect = (Rect){x, y, wide - finger - px(8), finger};
        button(B_ANALYSE, (Rect){x + wide - finger, y, finger, finger});
        y += finger + gap;
    }
    if (!low && wants_cards() && place_cards(x, y, wide, bottom - gap)) {
        ui.cards = 1;
        return;
    }
    if (!low && place_chips(x, &y, wide, px(36)) != x) y += px(36) + gap;
    if (ui.filter.text[0] || ui.focus == FOCUS_FILTER || row_total() > 8) {
        int group = 0;
        if (ui.gallery || (!place_rows() && ui.has_report && ui.cause_count && !ui.fingerprint)) {
            group = finger + px(8);
            button(ui.gallery ? B_GRID : B_GROUP, (Rect){x + wide - finger, y, finger, finger});
        }
        ui.filter_rect = (Rect){x, y, wide - group, finger};
        y += finger + gap;
    }
    /* what comes next has the whole width; the rest share a row, their words under them if they are many */
    int order[BUTTONS], count = bar_order(order), first = 0, bar = 0;
    while (first < count && is_primary(order[first])) first++;
    int others = count - first, high = px(others > 2 ? 54 : 44);
    ui.stacked = others > 2;
    if (others) {
        int w = (wide - px(8) * (others - 1)) / others;
        bar += high + px(8);
        for (int i = 0; i < others; i++) button(order[first + i], (Rect){x + i * (w + px(8)), bottom - bar, w, high});
    }
    for (int i = first - 1; i >= 0; i--) {
        bar += finger + px(8);
        button(order[i], (Rect){x, bottom - bar, wide, finger});
    }
    place_list(x, y, wide, bottom - bar - px(8));
}

static void layout(void) {
    memset(ui.shown, 0, sizeof(ui.shown));
    memset(ui.tiles, 0, sizeof(ui.tiles));
    ui.path_rect = ui.filter_rect = ui.view_rect = ui.fix_rect = ui.moves_rect = ui.time_rect = ui.detail_rect = ui.list = ui.rows = ui.stage.more = ui.watch.at = (Rect){0, 0, 0, 0};
    for (int i = 0; i < SAYS_MOST; i++) ui.stage.says[i].at = ui.stage.more;
    ui.cards = ui.compact = ui.stacked = 0;
    if (!ui.area_known) ui.area = (Rect){0, 0, ui.w, ui.h};
    ui.narrow = ui.area.w < px(700) || ui.area.h < px(560);
    if (ui.narrow) {
        layout_narrow();
        return;
    }
    Rect a = ui.area;
    int rail = px(212), m = px(24), gap = px(14), nav = tall_of(40), field = tall_of(42);
    for (int i = B_HOME; i <= nav_last(); i++) button(i, (Rect){a.x + px(12), a.y + px(96) + (i - B_HOME) * (nav + px(4)), rail - px(24), nav});
    for (int i = B_LANGUAGE; i <= B_THEME; i++)
        button(i, (Rect){a.x + px(12), a.y + a.h - px(16) - nav * 2 - px(4) + (i - B_LANGUAGE) * (nav + px(4)), rail - px(24), nav});

    int x = a.x + rail + m, wide = a.x + a.w - x - m, y = a.y + px(20), bottom = a.y + a.h - px(20);
    if (ui.watch.open) {
        int high = tall_of(38), back = has_button(B_BACK) ? button_width(B_BACK) + px(12) : 0, spans = place_spans(x + wide - px(20), y + px(20), high);
        if (back) button(B_BACK, (Rect){x + wide - px(20) - spans - back, y + px(20), back - px(12), high});
        ui.hero = (Rect){x, y, wide, hero_text(wide - spans - back) + hero_pad() * 2};
        y += ui.hero.h + gap;
        ui.watch.at = (Rect){x, y, wide, bottom - y};
        return;
    }
    int analyse = button_width(B_ANALYSE);
    ui.path_rect = (Rect){x, y, wide - analyse - px(8), field};
    button(B_ANALYSE, (Rect){x + wide - analyse, y, analyse, field});
    y += field + (hero_flat() ? px(26) : gap);

    ui.hero = (Rect){x, y, wide, hero_text(wide) + hero_pad() * 2 + (ui.busy ? px(8) : 0)};
    if (wants_cards() && place_cards(x, y + ui.hero.h + gap, wide, bottom)) {
        ui.cards = 1;
        return;
    }
    /* what can be done, right under what it is about */
    int order[BUTTONS], count = ui.home && !ui.locked ? 0 : bar_order(order), needed = 0, bar = tall_of(38);
    int left = x + hero_pad() + (hero_flat() ? 0 : hero_badge() + px(14)), room = x + wide - hero_pad() - left;
    for (int i = 0; i < count; i++) needed += button_width(order[i]) + px(8);
    ui.compact = needed - px(8) > room;
    if (count) {
        int at = left, top = ui.hero.y + ui.hero.h - hero_pad() + px(14) - (ui.busy ? px(8) : 0);
        for (int i = 0; i < count; i++) {
            int w = button_width(order[i]);
            if (at > left && at + w > left + room) at = left, top += bar + px(8);
            button(order[i], (Rect){at, top, w, bar});
            at += w + px(8);
        }
        ui.hero.h = top + bar + hero_pad() + (ui.busy ? px(8) : 0) - ui.hero.y;
    }
    y += ui.hero.h + (hero_flat() ? px(20) : gap);

    if (row_total() > 0 || ui.filter.text[0]) {
        int tool = tall_of(36), from = y, end = place_chips(x, &y, wide, tool), group = 0, find = px(250);
        int grouping = ui.gallery || (!place_rows() && ui.has_report && ui.cause_count && !ui.fingerprint), which = ui.gallery ? B_GRID : B_GROUP;
        if (grouping) group = ui.gallery ? tool + px(8) : button_width(which) + px(8);
        if (y == from && end + group + find > x + wide && grouping) group = tool + px(8); /* its tip says the rest */
        if (end + group + find > x + wide && end > x) {
            y += tool + px(8);
            if (grouping && !ui.gallery) group = button_width(which) + px(8);
            find = wide - group;
        }
        ui.filter_rect = (Rect){x + wide - find, y, find, tool};
        if (grouping) button(which, (Rect){x + wide - find - group, y, group - px(8), tool});
        y += tool + px(10);
    }
    place_list(x, y, wide, bottom);
    /* on the first screen, the folder of the one chosen is asked for on its own row */
    long row = ui.chosen - ui.top;
    if (ui.home && has_button(B_SHOW) && row >= 0 && row < rows_shown() + 1) {
        int w = button_width(B_SHOW), high = px(34), top = ui.rows.y + (int)row * row_height() - ui.slide + (row_height() - high) / 2;
        if (top >= ui.rows.y && top + high <= ui.rows.y + ui.rows.h) button(B_SHOW, (Rect){ui.rows.x + ui.rows.w - w - px(22), top, w, high});
    }
}

/* ---------- drawing ---------- */

static int inside(Rect r, int x, int y) { return x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h; }

static void line_in(Canvas *c, Face face, int size, uint32_t color, Rect r, const char *text) {
    if (text) text_draw(c, face, size, r.x, r.y + (r.h - text_height(size)) / 2, r.w, color, text, strlen(text));
}

static void line_middle(Canvas *c, Face face, int size, uint32_t color, Rect r, const char *text) {
    int w = text_width(face, size, text, strlen(text));
    if (w < r.w) {
        r.x += (r.w - w) / 2;
        r.w = w + 1;
    }
    line_in(c, face, size, color, r, text);
}

/* Text in a box, its lines broken at spaces, from line `from`. Returns how many it has. */
static long lines_of(Canvas *c, Face face, int size, uint32_t color, Rect r, const char *text, long from) {
    long line = 0;
    int tall = text_height(size) + px(2);
    if (!text) return 0;
    for (const char *p = text; *p;) {
        size_t whole = strcspn(p, "\n"), n = whole;
        if (text_width(face, size, p, n) > r.w) {
            /* the most words that fit; or letters, if one word does not */
            size_t low = 1, high = whole;
            while (low < high) {
                size_t mid = (low + high + 1) / 2;
                if (text_width(face, size, p, mid) <= r.w) low = mid;
                else high = mid - 1;
            }
            n = low;
            while (n > 1 && ((unsigned char)p[n] & 0xC0) == 0x80) n--;
            size_t space = n;
            /* or before a Chinese or Japanese character, which are written with no spaces */
            while (space > 0 && p[space] != ' ' && !((unsigned char)p[space] >= 0xE4 && (unsigned char)p[space] <= 0xE9)) space--;
            if (space > 0) n = space;
        }
        long at = line - from;
        if (c && at >= 0 && (int)(at + 1) * tall <= r.h + px(2)) text_draw(c, face, size, r.x, r.y + (int)at * tall, r.w + px(4), color, p, n);
        line++;
        p += n;
        if (*p == ' ' || *p == '\n') p++;
    }
    return line;
}

static long lines_in(Canvas *c, int size, uint32_t color, Rect r, const char *text, long from) { return lines_of(c, FACE_REGULAR, size, color, r, text, from); }

static uint32_t verdict_tone(void) {
    Verdict v = seen_verdict();
    return v == VERDICT_GOOD ? ui.c.good : v == VERDICT_BAD ? ui.c.bad : v == VERDICT_NOTHING ? ui.c.warn : ui.c.accent;
}

/* A square with round corners in a faint colour, and its icon. */
static void icon_tile(Canvas *c, Icon icon, int x, int y, int side, uint32_t tone) {
    fill_round(c, (Rect){x, y, side, side}, side / 4, tone, tone, 36);
    int size = side / 2;
    icon_draw(c, icon, x + (side - size) / 2, y + (side - size) / 2, size, tone);
}

/* Around what the keyboard is on. */
static void focus_ring(Canvas *c, Rect r, int radius, uint32_t ground) {
    fill_round(c, (Rect){r.x - px(3), r.y - px(3), r.w + px(6), r.h + px(6)}, radius + px(3), ui.c.accent, ui.c.accent, 255);
    fill_round(c, (Rect){r.x - px(1), r.y - px(1), r.w + px(2), r.h + px(2)}, radius + px(1), ground, ground, 255);
}

static const char *language_name(void) {
    static char language[64];
    snprintf(language, sizeof(language), "English");
    size_t n = strlen(ui.language);
    for (const char *line = ui.engine.languages ? ui.engine.languages() : ""; *line;) {
        size_t whole = strcspn(line, "\n");
        if (strncmp(line, ui.language, n) == 0 && line[n] == '\t') snprintf(language, sizeof(language), "%.*s", (int)(whole - n - 1), line + n + 1);
        line += whole + (line[whole] ? 1 : 0);
    }
    return language;
}

static const char *button_words(int b) { return b == B_LANGUAGE ? language_name() : button_label(b); }

static int button_off(int b) { return !ui.ready || (b == B_ANALYSE && (ui.busy || !ui.path_box.text[0])) || (b <= B_LANGUAGE && b != B_MONITOR && ui.busy); }

/* What can be done, with what it does. */
static void draw_card(Canvas *c, int b, int hot) {
    Rect r = ui.buttons[b];
    int first = is_primary(b), side = px(ui.narrow ? 40 : 44), pad = px(ui.narrow ? 14 : 18);
    uint32_t tone = first || hot ? ui.c.accent : between(ui.c.dim, ui.c.accent, 0.5f);
    card(c, r, px(12), between(ui.c.card, ui.c.accent, hot ? 0.10f : first ? 0.06f : 0), between(ui.c.line, ui.c.accent, hot ? 0.9f : first ? 0.55f : 0));
    Rect t = {r.x + pad, r.y + (r.h - side) / 2, side, side};
    if (first) {
        fill_round(c, t, side / 4, ui.c.primary_a, ui.c.primary_b, 255);
        icon_draw(c, button_icon(b), t.x + side / 4, t.y + side / 4, side / 2, ui.c.on_primary);
    } else {
        icon_tile(c, button_icon(b), t.x, t.y, side, tone);
    }
    int x = t.x + side + px(14), wide = r.x + r.w - pad - x, head = px(15), body = px(ui.narrow ? 12 : 13);
    int lines = line_count(FACE_REGULAR, body, wide, button_tip(b), 2);
    int tall = text_height(head) + px(2) + lines * (text_height(body) + px(2)), y = r.y + (r.h - tall) / 2;
    line_in(c, FACE_BOLD, head, ui.c.text, (Rect){x, y, wide, text_height(head)}, button_label(b));
    lines_in(c, body, ui.c.dim, (Rect){x, y + text_height(head) + px(2), wide, 2 * (text_height(body) + px(2))}, button_tip(b), 0);
}

static void draw_button(Canvas *c, int b) {
    Rect r = ui.buttons[b];
    int nav = b <= B_THEME, hot = ui.hot == b && !ui.asking, off = button_off(b), bottom = ui.narrow && b <= B_MONITOR && r.w >= px(60);
    uint32_t ground = nav ? ui.c.rail : b == B_GROUP || b == B_ANALYSE || (ui.narrow && b >= B_PREVIEW) ? ui.c.back : ui.c.card;
    if (b == B_HOME && bottom) fill_rect(c, (Rect){ui.area.x, r.y, ui.area.w, 1}, ui.c.line);
    if (ui.focus == FOCUS_BUTTON && ui.focus_id == b && !ui.asking) focus_ring(c, r, px(ui.cards && b >= B_PREVIEW ? 12 : 9), ground);
    if (ui.cards && b >= B_PREVIEW) {
        draw_card(c, b, hot);
        return;
    }
    if (b == B_PLAY || b == B_MOVES) {
        uint32_t fill = between(ui.c.card, ui.c.line, 0.35f);
        card(c, r, px(8), hot ? between(fill, ui.c.accent, 0.16f) : fill, between(ui.c.line, ui.c.accent, hot ? 0.8f : 0));
        int sign = px(ui.system.touch ? 18 : 15);
        if (b == B_PLAY) {
            icon_draw(c, ui.stage.playing ? ICON_PAUSE : ICON_PLAY, r.x + (r.w - sign) / 2, r.y + (r.h - sign) / 2, sign, ui.c.accent);
        } else {
            line_in(c, FACE_REGULAR, px(13), ui.c.text, (Rect){r.x + px(12), r.y, r.w - px(24) - sign, r.h}, button_label(b));
            icon_draw(c, ICON_LIST, r.x + r.w - sign - px(10), r.y + (r.h - sign) / 2, sign, ui.c.accent);
        }
        return;
    }
    if ((b >= B_SOLID && b <= B_AFTER) || (b >= B_SPAN && b <= B_SPAN_LAST)) {
        int here = b >= B_SPAN ? monitor_span(-1) == b - B_SPAN : b <= B_FLAT ? ui.stage.flat == (b == B_FLAT) : ui.stage.after == (b == B_AFTER);
        uint32_t tone = b == B_AFTER ? ui.c.good : b == B_BEFORE ? ui.c.warn : ui.c.accent;
        card(c, r, px(8), between(ui.c.card, tone, here ? 0.3f : hot ? 0.14f : 0), between(ui.c.line, tone, here ? 0.9f : 0));
        line_middle(c, FACE_BOLD, px(13), here ? ui.c.text : ui.c.dim, r, button_label(b));
        return;
    }
    uint32_t ink = off ? between(ground, ui.c.dim, 0.5f) : ui.c.text, icon = off ? ink : ui.c.accent;
    int fresh = b == B_ANALYSE && !off && !(ui.path && strcmp(ui.path, ui.path_box.text) == 0); /* something new to open */
    if ((b >= B_PREVIEW && is_primary(b)) || b == B_FIX || fresh) {
        float light = hot ? 0.14f : 0;
        fill_round(c, r, px(9), between(ui.c.primary_a, ui.c.on_primary, light), between(ui.c.primary_b, ui.c.on_primary, light), 255);
        ink = icon = ui.c.on_primary;
    } else if (nav) {
        int here = ui.watch.open ? b == B_MONITOR : (b == B_HOME && ui.home) || (b == B_FOLDER && ui.browsing && ui.browsing != BROWSE_FILE) || (b == B_FILE && ui.browsing == BROWSE_FILE);
        if (bottom && here) {
            int w = px(56);
            fill_round(c, (Rect){r.x + (r.w - w) / 2, r.y + px(6), w, px(28)}, px(14), ui.c.accent, ui.c.accent, 44);
        } else if (!bottom && ((hot && !off) || here)) {
            fill_round(c, r, px(9), ui.c.accent, ui.c.accent, here ? 40 : 22);
        }
        if (!hot && !off && !here) icon = ui.c.dim;
    } else {
        uint32_t fill = between(ui.c.card, ui.c.line, 0.35f);
        card(c, r, px(9), off ? ground : hot ? between(fill, ui.c.accent, 0.16f) : fill, off ? between(ground, ui.c.line, 0.6f) : between(ui.c.line, ui.c.accent, hot ? 0.8f : 0));
    }
    int size = px(ui.system.touch ? 18 : 16);
    Icon sign = b == B_COPY && ui.copied ? ICON_CHECK : button_icon(b);
    if (bottom) { /* as phones have them */
        static const char *const labels[] = {"Home", "Folder", "File", "Performance"};
        int wide = px(20);
        icon_draw(c, sign, r.x + (r.w - wide) / 2, r.y + px(10), wide, icon);
        line_middle(c, FACE_REGULAR, px(12), ink, (Rect){r.x + px(4), r.y + px(36), r.w - px(8), px(18)}, T(labels[b]));
        return;
    }
    if (ui.stacked && b >= B_PREVIEW && !is_primary(b)) {
        const char *label = button_label(b);
        icon_draw(c, sign, r.x + (r.w - size) / 2, r.y + px(9), size, icon);
        line_middle(c, FACE_REGULAR, px(11), ink, (Rect){r.x + px(3), r.y + px(31), r.w - px(6), px(16)}, label);
        return;
    }
    if (r.w < px(60)) {
        icon_draw(c, sign, r.x + (r.w - size) / 2, r.y + (r.h - size) / 2, size, icon);
        return;
    }
    int lead = px(14), words = text_width(FACE_REGULAR, px(14), button_words(b), strlen(button_words(b)));
    if (ui.narrow && !nav && r.w > words + px(52)) lead = (r.w - words - px(24)) / 2;
    icon_draw(c, sign, r.x + lead, r.y + (r.h - size) / 2, size, icon);
    line_in(c, FACE_REGULAR, px(14), ink, (Rect){r.x + lead + px(24), r.y, r.w - lead - px(28), r.h}, button_words(b));
}

static int edit_room(const Edit *e) { return (e == &ui.filter ? ui.filter_rect.w : ui.path_rect.w) - px(52); }

/* From where a text longer than its box shows: its end is what tells it from others, and where the caret is. */
static size_t edit_from(const Edit *e) {
    size_t from = 0;
    while (text_width(FACE_REGULAR, px(14), e->text + from, e->caret - from) > edit_room(e)) {
        from++;
        while (((unsigned char)e->text[from] & 0xC0) == 0x80) from++;
    }
    return from;
}

static void draw_edit(Canvas *c, Rect r, const Edit *e, Icon icon, const char *hint, int focused, const char *note) {
    if (focused) fill_round(c, (Rect){r.x - px(2), r.y - px(2), r.w + px(4), r.h + px(4)}, px(11), ui.c.accent, ui.c.accent, 60);
    card(c, r, px(9), ui.c.field, focused ? ui.c.accent : ui.c.line);
    icon_draw(c, icon, r.x + px(13), r.y + (r.h - px(15)) / 2, px(15), focused ? ui.c.accent : ui.c.dim);
    Rect in = {r.x + px(38), r.y, edit_room(e), r.h};
    int size = px(14), note_w = text_width(FACE_REGULAR, px(12), note, strlen(note));
    if (note_w) {
        line_in(c, FACE_REGULAR, px(12), ui.c.dim, (Rect){r.x + r.w - note_w - px(12), r.y, note_w + 1, r.h}, note);
        in.w -= note_w;
    }
    if (!e->text[0]) line_in(c, FACE_REGULAR, size, ui.c.dim, in, hint);
    size_t from = edit_from(e);
    if (focused && e->anchor != e->caret) {
        size_t a = e->anchor < e->caret ? e->anchor : e->caret, b = e->anchor < e->caret ? e->caret : e->anchor;
        if (a < from) a = from;
        int x0 = in.x + text_width(FACE_REGULAR, size, e->text + from, a - from), x1 = in.x + text_width(FACE_REGULAR, size, e->text + from, b - from);
        if (x1 > in.x + in.w) x1 = in.x + in.w;
        fill_round(c, (Rect){x0, r.y + px(8), x1 - x0, r.h - px(16)}, px(3), ui.c.accent, ui.c.accent, 90);
    }
    line_in(c, FACE_REGULAR, size, ui.c.text, in, e->text + from);
    if (focused) {
        int at = in.x + text_width(FACE_REGULAR, size, e->text + from, e->caret - from);
        fill_rect(c, (Rect){at, r.y + r.h / 2 - size / 2 - px(2), px(1) > 0 ? px(1) : 1, size + px(5)}, ui.c.accent);
    }
}

static Icon row_icon(size_t row) {
    const char *what = row_kind(row);
    int tile = row_tile(row);
    if (ui.browsing) return strcmp(what, "Folder") == 0 ? ICON_FOLDER : ICON_FILE;
    if (ui.home) return strcmp(what, "Recent") == 0 ? ICON_CLOCK : tile == 1 ? ICON_GLOBE : tile == 2 ? ICON_CUBE : tile == 3 ? ICON_IMAGE : ICON_BOX;
    if (ui.gallery) return tile == 1 ? ICON_CUBE : ICON_IMAGE;
    if (ui.converted == 3) return tile == 1 ? ICON_ALERT : tile == 2 ? ICON_CHECK : ICON_INFO;
    if (ui.converted == 2) return tile == 1 ? ICON_CHECK : tile == 2 ? ICON_WRENCH : ICON_HAMMER;
    if (ui.inspecting) return tile == 1 ? ICON_CUBE : tile == 2 ? ICON_EYE : ICON_BOX;
    if (strcmp(what, "Change") == 0) return ICON_WRENCH;
    return tile == 1 ? ICON_ALERT : tile == 2 ? ICON_EYE : tile == 3 ? ICON_CROSS : ICON_INFO;
}

static uint32_t row_tone(size_t row) {
    const char *what = row_kind(row);
    int tile = row_tile(row);
    if (ui.browsing || strcmp(what, "Recent") == 0 || (!place_rows() && strcmp(what, "Change") == 0)) return ui.c.accent;
    return !tile ? ui.c.warn : !place_rows() && tile == 1 ? ui.c.bad : !place_rows() && tile == 4 ? ui.c.accent : tile_tone(tile);
}

/* What it is, its words, and at the end what else there is room for. */
static int draw_thumb(Canvas *c, size_t row, int x, int y, int side, int radius);

/* Where a place of the first screen is: when it was played, and the end of its path, which is what
 * tells it from others. */
static const char *where_is(size_t row) {
    static char text[4096];
    const Place *p = &ui.places[row];
    const char *from = p->path, *more = p->more ? p->more : "";
    int parts = 0;
    for (const char *at = from + strlen(from); at > from && parts < 3; at--)
        if ((at[-1] == '/' || at[-1] == '\\') && at[0] && ++parts == 3) from = at;
    snprintf(text, sizeof(text), "%s%s%s%s", more, *more ? "  \xC2\xB7  " : "", from > p->path + 1 ? "...  " : "", from);
    return text;
}

static void draw_row(Canvas *c, Rect r, size_t row, int chosen, int hot) {
    int side = px(ui.home || (ui.narrow && !ui.browsing) ? 36 : 26), x = r.x + px(12), end = r.x + r.w - px(12), small = px(12);
    uint32_t tone = row_tone(row);
    if (chosen || hot) fill_round(c, (Rect){r.x + px(5), r.y + 1, r.w - px(5), r.h - 2}, px(8), ui.c.accent, ui.c.accent, chosen ? 42 : 18);
    if (!ui.home || !draw_thumb(c, row, x, r.y + (r.h - side) / 2, side, side / 5)) icon_tile(c, row_icon(row), x, r.y + (r.h - side) / 2, side, tone);
    x += side + px(12);
    const char *label = ui.browsing ? "" : T(row_kind(row)), *path = place_rows() && !ui.browsing && ui.converted != 3 ? (ui.home ? where_is(row) : ui.places[row].path) : "";
    int label_w = text_width(FACE_REGULAR, small, label, strlen(label));
    if (ui.narrow && !ui.browsing) {
        line_in(c, FACE_REGULAR, px(15), ui.c.text, (Rect){x, r.y + px(8), end - x, px(22)}, row_text(row));
        line_in(c, FACE_REGULAR, small, tone, (Rect){x, r.y + px(30), end - x, px(19)}, label);
        if (*path && label_w + px(40) < end - x) line_in(c, FACE_REGULAR, small, ui.c.dim, (Rect){x + label_w + px(8), r.y + px(30), end - x - label_w - px(8), px(19)}, path);
        return;
    }
    if (label_w > r.w / 3) label_w = r.w / 3;
    if (ui.home && chosen && ui.shown[B_SHOW]) {
        end = ui.buttons[B_SHOW].x - px(12);
    } else if (ui.home) {
        Rect t = {end - label_w - px(16), r.y + (r.h - px(22)) / 2, label_w + px(16), px(22)};
        fill_round(c, t, px(11), tone, tone, 32);
        line_in(c, FACE_REGULAR, small, tone, (Rect){t.x + px(8), t.y, label_w + 1, t.h}, label);
        end = t.x - px(12);
    } else if (*label) {
        if (use_causes() && !ui.fingerprint && ui.causes[row].repairs && *ui.causes[row].repairs) { /* it can be repaired here */
            icon_draw(c, ICON_WRENCH, end - label_w - px(22), r.y + (r.h - px(14)) / 2, px(14), ui.c.good);
            label_w += px(22);
            line_in(c, FACE_REGULAR, small, tone, (Rect){end - label_w + px(22), r.y, label_w - px(22) + 1, r.h}, label);
            label = "";
        }
        int column = ui.inspecting && r.w > px(560) && label_w < px(150) ? px(150) : label_w;
        line_in(c, FACE_REGULAR, small, tone, (Rect){end - label_w, r.y, label_w + 1, r.h}, label);
        end -= column + px(14);
    }
    if (ui.home) {
        line_in(c, FACE_BOLD, px(14), ui.c.text, (Rect){x, r.y + px(9), end - x, px(21)}, row_text(row));
        line_in(c, FACE_REGULAR, small, ui.c.dim, (Rect){x, r.y + px(30), end - x, px(18)}, path);
        return;
    }
    if (*path) {
        int w = text_width(FACE_BOLD, px(13), path, strlen(path));
        if (w > (end - x) / 2) w = (end - x) / 2;
        line_in(c, FACE_BOLD, px(13), ui.c.text, (Rect){end - w, r.y, w + 1, r.h}, path);
        end -= w + px(14);
    }
    line_in(c, FACE_REGULAR, px(14), ui.c.text, (Rect){x, r.y, end - x, r.h}, row_text(row));
}

/* ---------- small pictures ---------- */

static uint32_t thumb_ground(void) { return between(ui.c.card, ui.c.dim, 0.16f); }

/* The place of a picture, or -1. */
static int thumb_at(const char *view, int side) {
    for (int i = 0; i < THUMBS_MOST; i++)
        if (ui.thumbs[i].view && ui.thumbs[i].side == side && ui.thumbs[i].ground == thumb_ground() && strcmp(ui.thumbs[i].view, view) == 0) return i;
    return -1;
}

/* Draws one, in the place of the one not seen for longest. */
static void make_thumb(const char *view, int side) {
    int at = 0, what = 0;
    size_t count = (size_t)side * (size_t)side;
    /* large ones are few: some 24 MB in all */
    int most = (int)(((size_t)24 << 20) / (count * 4));
    if (most > THUMBS_MOST) most = THUMBS_MOST;
    if (most < 48) most = 48;
    for (int i = 0; i < THUMBS_MOST; i++) {
        if (i >= most && ui.thumbs[i].view) {
            free(ui.thumbs[i].view), free(ui.thumbs[i].pixels);
            ui.thumbs[i].view = NULL, ui.thumbs[i].pixels = NULL;
        }
        if (i < most && ui.thumbs[at].view && (!ui.thumbs[i].view || ui.thumbs[i].seen < ui.thumbs[at].seen)) at = i;
    }
    free(ui.thumbs[at].view);
    free(ui.thumbs[at].pixels);
    ui.thumbs[at].view = copy_of(view);
    ui.thumbs[at].side = side;
    ui.thumbs[at].ground = thumb_ground();
    ui.thumbs[at].seen = ui.moment;
    ui.thumbs[at].pixels = NULL;
    View *v = ui.engine.view_open(view, &what);
    if (!v) return;
    uint32_t *pixels = malloc(count * 4);
    if (pixels) {
        int flat = !(what & 1);
        /* a place's picture fills its square: a world's is wide */
        double zoom = !ui.home ? 1 : strstr(view, "world_icon") ? 1.95 : 1.09;
        ui.engine.view_draw(v, flat, flat ? 0 : 215, flat ? 0 : 18, zoom, thumb_ground(), pixels, side, side);
        ui.thumbs[at].pixels = pixels;
    }
    ui.engine.view_close(v);
}

static int thumb_side(void) { return as_pictures() ? cell_wide() - px(20) : ui.home ? px(36) : 0; }

static const char *row_view(size_t row) {
    const char *view = place_rows() && !ui.browsing ? ui.places[row].view : NULL;
    return view && *view ? view : NULL;
}

/* The first row on the window whose picture is not drawn yet; or NULL. */
static const char *missing_thumb(void) {
    int side = thumb_side();
    if (side <= 0 || ui.rows.h <= 0 || ui.busy || ui.cards) return NULL;
    for (long i = ui.top * columns(); i < (long)ui.view_count && i < (ui.top + rows_shown() + 1) * columns(); i++) {
        const char *view = row_view(ui.view[i]);
        if (view && thumb_at(view, side) < 0) return view;
    }
    return NULL;
}

int ui_loading(void) { return missing_thumb() != NULL; }

/* Draws the picture of a row, its corners round. Returns 0 if there is none. */
static int draw_thumb(Canvas *c, size_t row, int x, int y, int side, int radius) {
    const char *view = row_view(row);
    int at = view ? thumb_at(view, side) : -1;
    if (at < 0 || !ui.thumbs[at].pixels) return 0;
    ui.thumbs[at].seen = ui.moment;
    const uint32_t *from = ui.thumbs[at].pixels;
    for (int j = 0; j < side; j++) {
        if (y + j < c->clip.y || y + j >= c->clip.y + c->clip.h || y + j < 0 || y + j >= c->h) continue;
        /* how much of the line the round corners leave out */
        int in = 0, edge = j < radius ? radius - j : j >= side - radius ? j - (side - radius) + 1 : 0;
        while (edge && in < radius && (radius - in) * (radius - in) + edge * edge > radius * radius) in++;
        for (int i = in; i < side - in; i++)
            if (x + i >= c->clip.x && x + i < c->clip.x + c->clip.w && x + i >= 0 && x + i < c->w) c->pixels[(size_t)(y + j) * (size_t)c->w + (size_t)(x + i)] = from[j * side + i];
    }
    return 1;
}

/* What tells a model from the others: the end of its name. */
static const char *short_name(const char *name) {
    const char *p = strrchr(name, '/');
    if (!p) p = strrchr(name, ':');
    if (p && p[1]) return p + 1;
    return strncmp(name, "geometry.", 9) == 0 ? name + 9 : name;
}

/* A row of the gallery, as a picture with its name under it. */
static void draw_cell(Canvas *c, Rect r, size_t row, int chosen, int hot) {
    Rect in = {r.x + px(4), r.y + px(3), r.w - px(8), r.h - px(6)};
    int side = thumb_side(), x = in.x + (in.w - side) / 2, y = in.y + px(6);
    uint32_t tone = row_tone(row);
    card(c, in, px(10), between(ui.c.card, ui.c.accent, chosen ? 0.22f : hot ? 0.1f : 0.02f), between(ui.c.line, ui.c.accent, chosen ? 1 : hot ? 0.6f : 0));
    if (!draw_thumb(c, row, x, y, side, px(7))) {
        fill_round(c, (Rect){x, y, side, side}, px(7), thumb_ground(), thumb_ground(), 255);
        int sign = px(26);
        icon_draw(c, row_icon(row), x + (side - sign) / 2, y + (side - sign) / 2, sign, between(thumb_ground(), tone, 0.6f));
    }
    line_middle(c, FACE_REGULAR, px(12), ui.c.text, (Rect){in.x + px(6), y + side, in.w - px(12), in.y + in.h - y - side}, short_name(row_text(row)));
}

static int empty_home(void) { return ui.home && !ui.busy && !ui.locked && row_total() == 0; }

/* Nothing to choose: the place to drop something on, and a click chooses a folder. */
static void draw_empty_home(Canvas *c) {
    Rect r = ui.list;
    int dash = px(10), thin = px(1) > 0 ? px(1) : 1;
    uint32_t tone = between(ui.c.line, ui.c.accent, ui.hot_empty ? 0.9f : 0.35f);
    if (ui.hot_empty) fill_round(c, r, 0, ui.c.accent, ui.c.accent, 14);
    for (int x = r.x; x + dash <= r.x + r.w; x += dash * 2) {
        fill_rect(c, (Rect){x, r.y, dash, thin}, tone);
        fill_rect(c, (Rect){x, r.y + r.h - thin, dash, thin}, tone);
    }
    for (int y = r.y; y + dash <= r.y + r.h; y += dash * 2) {
        fill_rect(c, (Rect){r.x, y, thin, dash}, tone);
        fill_rect(c, (Rect){r.x + r.w - thin, y, thin, dash}, tone);
    }
    int side = px(64), y = r.y + (r.h - side - px(40)) / 2;
    if (y < r.y) return;
    icon_tile(c, ICON_FOLDER, r.x + (r.w - side) / 2, y, side, ui.c.accent);
    line_middle(c, FACE_REGULAR, px(14), ui.c.dim, (Rect){r.x + px(12), y + side + px(14), r.w - px(24), px(24)}, T("Nothing found here. Choose a folder or a file above."));
}

static void draw_list(Canvas *c) {
    /* a list there is none of takes no room */
    if (ui.rows.h <= 0 || (ui.locked && ui.home && !row_total()) || (!ui.busy && !place_rows() && (!ui.has_report || ui.report.nothing || ui.report.cancelled))) return;
    if (empty_home()) {
        draw_empty_home(c);
        return;
    }
    if (ui.focus == FOCUS_LIST && ui.keyed && !ui.asking && ui.chosen < 0) focus_ring(c, ui.list, px(12), ui.c.back);
    card(c, ui.list, px(12), ui.c.card, ui.c.line);
    if (ui.busy) { /* where the rows are to be */
        uint32_t faint = between(ui.c.card, ui.c.line, 0.45f);
        for (int i = 0, y = ui.rows.y + px(10); i < 7 && y + px(26) < ui.rows.y + ui.rows.h; i++, y += px(44)) {
            uint32_t tone = between(faint, ui.c.card, (float)i / 7);
            fill_round(c, (Rect){ui.rows.x + px(12), y, px(26), px(26)}, px(7), tone, tone, 255);
            fill_round(c, (Rect){ui.rows.x + px(50), y + px(8), ui.rows.w * (70 - i * 13 % 37) / 100 - px(50), px(10)}, px(5), tone, tone, 255);
        }
        return;
    }
    clamp_top();
    Rect before = c->clip;
    c->clip = ui.rows;
    int scrolls = line_total() > rows_shown();
    ui.moment++;
    for (long i = ui.top * columns(); i < (long)ui.view_count && i < (ui.top + rows_shown() + 2) * columns(); i++) {
        Rect r = row_rect(i);
        int chosen = i == ui.chosen, hot = i == ui.hot_row && !ui.asking;
        if (as_pictures()) {
            draw_cell(c, r, ui.view[i], chosen, hot);
            continue;
        }
        r.w -= px(scrolls ? 14 : 5);
        draw_row(c, r, ui.view[i], chosen, hot);
    }
    c->clip = before;
    if (!ui.view_count && !ui.browsing) {
        const char *text = ui.filter.text[0] || ui.tile ? T("Nothing in the list matches the filter.") : T("No findings to list.");
        line_middle(c, FACE_REGULAR, px(14), ui.c.dim, (Rect){ui.rows.x + px(8), ui.rows.y + px(24), ui.rows.w - px(16), px(24)}, text);
    }
    if (scrolls) {
        Rect track = {ui.rows.x + ui.rows.w - px(9), ui.rows.y, px(5), ui.rows.h};
        int tall = (int)((long long)track.h * rows_shown() / (long long)line_total());
        if (tall < px(28)) tall = px(28);
        long long all = (long long)line_total() * row_height() - ui.rows.h;
        int at = all > 0 ? (int)((track.h - tall) * ((long long)ui.top * row_height() + ui.slide) / all) : 0;
        if (at > track.h - tall) at = track.h - tall;
        fill_round(c, (Rect){track.x, track.y + at, track.w, tall}, px(2), ui.c.dim, ui.c.dim, ui.pulling == PULL_BAR ? 230 : 130);
    }
}

static void draw_view(Canvas *c) {
    Rect r = ui.view_rect;
    if (!ui.stage.open || r.w <= 0 || r.h <= 0) return;
    /* neither black nor white: models of both colours stand out */
    uint32_t ground = between(ui.c.card, ui.c.dim, strcmp(ui.theme, "light") == 0 ? 0.28f : 0.34f);
    if (!ui.stage.pixels || ui.stage.w != r.w || ui.stage.h != r.h) {
        free(ui.stage.pixels);
        ui.stage.pixels = malloc((size_t)r.w * (size_t)r.h * 4);
        ui.stage.w = r.w;
        ui.stage.h = r.h;
        ui.stage.stale = 1;
    }
    if (!ui.stage.pixels) return;
    if (ui.stage.stale || ui.stage.ground != ground) {
        int flat = ui.stage.flat;
        ui.engine.view_draw(ui.stage.open, flat, ui.stage.from[flat].turn, ui.stage.from[flat].tilt, ui.stage.from[flat].zoom, ground, ui.stage.pixels, r.w, r.h);
        ui.stage.stale = 0;
        ui.stage.ground = ground;
    }
    for (int y = 0; y < r.h && r.y + y < c->h; y++)
        if (r.y + y >= 0 && r.x >= 0 && r.x + r.w <= c->w) memcpy(c->pixels + (size_t)(r.y + y) * (size_t)c->w + (size_t)r.x, ui.stage.pixels + (size_t)y * (size_t)r.w, (size_t)r.w * 4);
    if (!ui.stage.moved) { /* how it is moved, until somebody does */
        const char *how = ui.system.touch ? T("One finger turns it, two move it and bring it nearer") : ui.stage.flat ? T("Drag to move it, wheel to zoom") : T("Drag: turn. Press the wheel and drag: move. Wheel: zoom");
        int size = px(12), wide = text_width(FACE_REGULAR, size, how, strlen(how)) + px(20);
        if (wide > r.w - px(16)) wide = r.w - px(16);
        Rect at = {r.x + (r.w - wide) / 2, r.y + r.h - px(32), wide, px(24)};
        fill_round(c, at, px(12), ui.c.card, ui.c.card, 190);
        line_middle(c, FACE_REGULAR, size, ui.c.text, (Rect){at.x + px(8), at.y, at.w - px(16), at.h}, how);
    }
}

/* Where its animation is: a line to go through, and the seconds. */
static void draw_time(Canvas *c) {
    Rect t = ui.time_rect;
    if (!t.h) return;
    double length = ui.stage.now >= 0 ? ui.stage.moves[ui.stage.now].length : 0, at = ui.stage.time;
    if (length > 0 && ui.stage.now >= 0 && ui.stage.moves[ui.stage.now].repeats) at -= length * (double)(long)(at / length);
    char text[48];
    if (length > 0) {
        Rect line = {t.x, t.y + t.h / 2 - px(1), t.w, px(3)}, done = line;
        done.w = (int)((double)line.w * at / length);
        fill_round(c, line, px(1), ui.c.line, ui.c.line, 255);
        if (done.w > 0) fill_round(c, done, px(1), ui.c.accent, ui.c.accent, 255);
        int knob = px(ui.pulling == PULL_TIME ? 13 : 11), x = t.x + done.w - knob / 2;
        fill_round(c, (Rect){x, t.y + (t.h - knob) / 2, knob, knob}, knob / 2, ui.c.accent, ui.c.accent, 255);
        snprintf(text, sizeof(text), "%.1f / %.1f s", at, length);
    } else {
        snprintf(text, sizeof(text), "%.1f s", at);
    }
    Rect play = ui.buttons[B_PLAY];
    int wide = text_width(FACE_REGULAR, px(13), text, strlen(text));
    line_in(c, FACE_REGULAR, px(13), ui.c.dim, (Rect){t.x + t.w - wide, play.y, wide + 1, play.h}, text);
}

/* What is said of a creature, each a thing to press. Returns how tall they are. */
static int draw_says(Canvas *c, Rect in) {
    int x = in.x, y = in.y, high = tall_of(28), size = px(12), gap = px(6), lines = 1;
    for (int i = 0; i < ui.stage.say_count; i++) {
        const char *words = say_words(i);
        int wide = text_width(FACE_REGULAR, size, words, strlen(words)) + px(22), on = ui.stage.says[i].value != 0, last = i + 1 == ui.stage.say_count;
        int most = ui.narrow ? 2 : 3, room = in.x + in.w - (lines == most && !last ? px(40) : 0);
        if (x > in.x && x + wide > room) {
            if (lines == most) { /* the rest, one after another */
                ui.stage.more = (Rect){x, y, px(34), high};
                card(c, ui.stage.more, high / 2, ui.c.card, ui.c.line);
                line_middle(c, FACE_BOLD, size, ui.c.dim, ui.stage.more, "...");
                break;
            }
            x = in.x;
            y += high + gap;
            lines++;
        }
        Rect r = {x, y, wide, high};
        if (y + high > in.y + in.h) break;
        ui.stage.says[i].at = r;
        if (ui.focus == FOCUS_BUTTON && ui.focus_id == STOP_SAYS + i && !ui.asking) focus_ring(c, r, high / 2, ui.c.card);
        card(c, r, high / 2, between(ui.c.card, ui.c.accent, on ? 0.28f : 0), between(ui.c.line, ui.c.accent, on ? 0.9f : 0));
        line_middle(c, FACE_REGULAR, size, on ? ui.c.text : ui.c.dim, r, words);
        x += wide + gap;
    }
    return y + high - in.y + px(8);
}

/* What was pressed of it, or -1. */
static int say_at(int x, int y) {
    for (int i = 0; i < ui.stage.say_count; i++)
        if (inside(ui.stage.says[i].at, x, y)) return i;
    return -1;
}

/* What is chosen: what it is, how to fix it, and what it touches. The first character of a line may
 * say what the line is: \1 a title, \2 a label, \3 what to do. */
static void draw_detail(Canvas *c) {
    Rect r = ui.detail_rect;
    ui.detail_lines = 0;
    if (!r.h) return;
    card(c, r, px(12), ui.c.card, ui.c.line);
    draw_view(c);
    draw_time(c);
    Rect in = {r.x + px(16), r.y + px(13), r.w - px(32), r.h - px(24)}, before = c->clip;
    int seen = ui.view_rect.h + ui.moves_rect.h;
    in.y += seen, in.h -= seen + ui.fix_rect.h;
    if (in.h <= 0) return;
    int size = detail_size(), tall = detail_line();
    c->clip = (Rect){in.x - px(4), in.y, in.w + px(8), in.h};
    if (is_mixed() && ui.moves_rect.h && ui.stage.say_count) {
        c->clip = in;
        int used = draw_says(c, in);
        in.y += used, in.h -= used;
        c->clip = (Rect){in.x - px(4), in.y, in.w + px(8), in.h};
        if (in.h <= 0) {
            c->clip = before;
            return;
        }
    }
    if (ui.stage.now >= 0 && ui.moves_rect.h) {
        /* what of it is not the game's own doing */
        const char *needs = ui.stage.moves[ui.stage.now].needs;
        char *about = *needs ? filled(T("Only the game knows this, and here it counts as 0: {0}"), 1, needs) : ui.stage.moves[ui.stage.now].walks ? copy_of(T("Shown as someone who walks.")) : NULL;
        if (about) {
            int lines = (int)lines_in(c, px(12), ui.c.dim, (Rect){in.x, in.y, in.w, in.h}, about, 0), used = lines * (text_height(px(12)) + px(2)) + px(6);
            in.y += used, in.h -= used;
            c->clip.y += used, c->clip.h -= used;
            free(about);
            if (in.h <= 0) {
                c->clip = before;
                return;
            }
        }
    }
    for (const char *p = ui.detail; p && *p;) {
        size_t n = strcspn(p, "\n");
        char kind = *p >= 1 && *p <= 3 ? *p : 0;
        char *one = malloc(n + 1);
        if (!one) break;
        snprintf(one, n + 1, "%.*s", (int)(kind ? n - 1 : n), p + (kind ? 1 : 0));
        uint32_t ink = kind == 2 ? ui.c.dim : kind == 3 ? ui.c.good : ui.c.text;
        Face face = kind == 1 ? FACE_BOLD : FACE_REGULAR;
        int lead = kind == 3 ? px(22) : 0, at = in.y + (int)(ui.detail_lines - ui.detail_top) * tall;
        long lines = lines_of(NULL, face, size, 0, (Rect){0, 0, in.w - lead, 0}, one, 0);
        if (lead) icon_draw(c, ICON_WRENCH, in.x, at + (tall - px(14)) / 2, px(14), ink);
        if (at + (int)lines * tall > in.y && at < in.y + in.h) lines_of(c, face, size, ink, (Rect){in.x + lead, at, in.w - lead, (int)lines * tall}, one, 0);
        free(one);
        ui.detail_lines += lines ? lines : 1;
        p += n + (p[n] ? 1 : 0);
    }
    c->clip = before;
    long shown = in.h / tall;
    if (ui.detail_lines > shown && shown > 0) {
        int high = (int)(in.h * shown / ui.detail_lines), at = (int)((long)(in.h - high) * ui.detail_top / (ui.detail_lines - shown));
        if (at > in.h - high) at = in.h - high;
        fill_round(c, (Rect){r.x + r.w - px(9), in.y + at, px(5), high}, px(2), ui.c.dim, ui.c.dim, 130);
    }
}

static void draw_question(Canvas *c) {
    fill_round(c, (Rect){0, 0, ui.w, ui.h}, 0, 0, 0, strcmp(ui.theme, "light") == 0 ? 90 : 150);
    Rect a = ui.area;
    int step = tall_of(38), wide = px(ui.item_count ? 440 : 520), m = px(ui.narrow ? 18 : 24), size = px(14), tall = text_height(size) + px(2), big = px(17), head_tall = text_height(big) + px(2);
    if (wide > a.w - px(24)) wide = a.w - px(24);
    Rect inner = {0, 0, wide - m * 2, 1 << 20};
    int body = ui.body && *ui.body ? (int)lines_in(NULL, size, 0, inner, ui.body, 0) * tall + px(14) : 0;
    int head = (int)lines_of(NULL, FACE_BOLD, big, 0, inner, ui.question, 0) * head_tall, foot = tall_of(40);
    int most = (a.h - px(180)) / step, items = ui.item_count < most ? ui.item_count : most > 1 ? most : 1;
    int rest = m * 2 + head + px(10) + items * step + (items ? px(14) : 0) + foot, high = rest + body;
    if (high > a.h && body) { /* the buttons have to be there, whatever it says */
        body = a.h - rest > tall ? a.h - rest : tall;
        high = rest + body;
    }
    Rect r = {a.x + (a.w - wide) / 2, a.y + (a.h - high) / 2, wide, high};
    ui.ask_card = r;
    for (int i = 5; i >= 1; i--) fill_round(c, (Rect){r.x - px(i * 3), r.y - px(i * 2), r.w + px(i * 6), r.h + px(i * 6)}, px(14 + i * 3), 0, 0, 16);
    card(c, r, px(14), ui.c.card, between(ui.c.line, ui.c.accent, 0.4f));
    int y = r.y + m;
    lines_of(c, FACE_BOLD, big, ui.c.text, (Rect){r.x + m, y, inner.w, head}, ui.question, 0);
    y += head + px(10);
    if (body) lines_in(c, size, ui.c.dim, (Rect){r.x + m, y, inner.w, body}, ui.body, 0);
    y += body;
    int first = ui.item >= items ? ui.item - items + 1 : 0;
    for (int i = 0; i < ui.item_count; i++) {
        ui.item_rects[i] = (Rect){0, 0, 0, 0};
        if (i < first || i >= first + items) continue;
        Rect row = {r.x + m - px(6), y, inner.w + px(12), step - px(2)};
        ui.item_rects[i] = row;
        if (i == ui.item || i == ui.hot_item) fill_round(c, row, px(8), ui.c.accent, ui.c.accent, i == ui.item ? 46 : 20);
        line_in(c, FACE_REGULAR, size, ui.c.text, (Rect){row.x + px(12), row.y, row.w - px(44), row.h}, ui.items[i]);
        if (i == ui.item) icon_draw(c, ICON_CHECK, row.x + row.w - px(28), row.y + (row.h - px(16)) / 2, px(16), ui.c.accent);
        y += step;
    }
    if (items) y += px(14);
    const char *yes = answer_label(1), *no = answer_label(0);
    int yes_w = text_width(FACE_REGULAR, size, yes, strlen(yes)) + px(44), no_w = text_width(FACE_REGULAR, size, no, strlen(no)) + px(44);
    ui.yes = (Rect){r.x + wide - m - yes_w, y, yes_w, foot};
    if (!ui.on_no && !ui.system.touch) focus_ring(c, ui.yes, px(9), ui.c.card);
    float light = ui.hot_answer == 1 ? 0.14f : 0;
    fill_round(c, ui.yes, px(9), between(ui.c.primary_a, ui.c.on_primary, light), between(ui.c.primary_b, ui.c.on_primary, light), 255);
    line_middle(c, FACE_REGULAR, size, ui.c.on_primary, ui.yes, yes);
    ui.no = (Rect){0, 0, 0, 0};
    if (ui.asking != ASK_TOLD) {
        ui.no = (Rect){ui.yes.x - px(12) - no_w, y, no_w, foot};
        if (ui.on_no && !ui.system.touch) focus_ring(c, ui.no, px(9), ui.c.card);
        card(c, ui.no, px(9), ui.hot_answer == 2 ? between(ui.c.card, ui.c.accent, 0.16f) : between(ui.c.card, ui.c.line, 0.35f), ui.c.line);
        line_middle(c, FACE_REGULAR, size, ui.c.text, ui.no, no);
    }
}

/* What is open, or what is going on, with its verdict. */
static void draw_hero(Canvas *c) {
    uint32_t tone = verdict_tone();
    Verdict verdict = seen_verdict();
    int pad = hero_pad(), badge = hero_badge(), flat = hero_flat(), x = ui.hero.x + pad, y = ui.hero.y + pad;
    if (!flat) {
        int plain = verdict == VERDICT_NONE;
        card(c, ui.hero, px(14), between(ui.c.card, tone, plain ? 0 : 0.05f), between(ui.c.line, tone, plain ? 0 : 0.35f));
        fill_round(c, (Rect){x, y, badge, badge}, badge / 2, tone, tone, 44);
        Icon sign = ui.watch.open && verdict != VERDICT_BAD ? ICON_PULSE : ui.browsing ? ICON_FOLDER : verdict == VERDICT_GOOD ? ICON_CHECK : plain ? ICON_SEARCH : ICON_ALERT;
        icon_draw(c, sign, x + badge / 4, y + badge / 4, badge / 2, tone);
        x += badge + px(14);
    }
    int wide = ui.hero.x + ui.hero.w - pad - x, size = hero_head_size(), tall = text_height(size) + px(2), small = hero_body_size();
    int text = ui.hero_head * tall + ui.hero_body * (text_height(small) + px(2)) + (ui.hero_body ? px(2) : 0);
    if (!flat && text < badge) y += (badge - text) / 2;
    lines_of(c, FACE_BOLD, size, verdict == VERDICT_BAD || verdict == VERDICT_NOTHING ? tone : ui.c.text, (Rect){x, y, wide, ui.hero_head * tall}, seen_header(), 0);
    y += ui.hero_head * tall + px(2);
    lines_in(c, small, ui.c.dim, (Rect){x, y, wide, ui.hero_body * (text_height(small) + px(2))}, seen_summary(), 0);
    if (hero_bar()) {
        Rect track = {ui.hero.x + pad, ui.hero.y + ui.hero.h - px(12), ui.hero.w - pad * 2, px(4)}, done = track;
        fill_round(c, track, px(2), ui.c.line, ui.c.line, 255);
        if (ui.steps) {
            done.w = (int)((long long)track.w * (ui.step + 1) / ui.steps);
        } else {
            done.w = track.w / 4;
            done.x += (ui.phase * px(12)) % (track.w - done.w + 1);
        }
        if (done.w > track.w) done.w = track.w;
        fill_round(c, done, px(2), ui.c.accent, ui.c.accent2, 255);
    }
}

static void draw_chip(Canvas *c, int i) {
    Rect r = ui.tiles[i];
    uint32_t ink = tile_tone(i);
    int active = ui.tile == i, hot = ui.hot_tile == i && !ui.asking;
    if (ui.focus == FOCUS_BUTTON && ui.focus_id == BUTTONS + i && !ui.asking) focus_ring(c, r, r.h / 2, ui.c.back);
    card(c, r, r.h / 2, active ? between(ui.c.back, ink, 0.18f) : hot ? between(ui.c.card, ink, 0.1f) : ui.c.card, active ? ink : between(ui.c.line, ink, hot ? 0.5f : 0));
    char number[32];
    snprintf(number, sizeof(number), "%zu", ui.tile_counts[i]);
    int w = text_width(FACE_BOLD, px(14), number, strlen(number));
    line_in(c, FACE_BOLD, px(14), ink, (Rect){r.x + px(14), r.y, w + 1, r.h}, number);
    line_in(c, FACE_REGULAR, px(13), active ? ui.c.text : ui.c.dim, (Rect){r.x + px(20) + w, r.y, r.w - w - px(30), r.h}, tile_label(i));
}

/* What an icon alone does not say, under the pointer. */
static void draw_tip(Canvas *c) {
    int b = ui.hot;
    if (b < B_GROUP || (b >= B_SPAN && b <= B_SPAN_LAST) || ui.asking || ui.system.touch || !ui.shown[b] || ui.buttons[b].w >= px(60)) return;
    Rect of = ui.buttons[b];
    const char *label = button_label(b);
    int size = px(13), w = text_width(FACE_REGULAR, size, label, strlen(label)) + px(20), h = px(30);
    Rect r = {of.x + (of.w - w) / 2, of.y + of.h + px(6), w, h};
    if (r.x + r.w > ui.w - px(6)) r.x = ui.w - px(6) - r.w;
    if (r.y + r.h > ui.h) r.y = of.y - h - px(6);
    card(c, r, px(7), between(ui.c.card, ui.c.text, 0.08f), ui.c.line);
    line_middle(c, FACE_REGULAR, size, ui.c.text, r, label);
}

void ui_draw(uint32_t *pixels, int w, int h) {
    Canvas canvas = {pixels, w, h, {0, 0, w, h}}, *c = &canvas;
    if (ui.dirty == 2 && ui.drawn == pixels && ui.w == w && ui.h == h && !ui.asking && ui.view_rect.h) {
        /* the rest is as it was: what moves is all there is to draw */
        draw_view(c);
        if (ui.moves_rect.h) {
            fill_rect(c, ui.moves_rect, ui.c.card);
            draw_time(c);
        }
        for (int b = B_SOLID; b <= B_MOVES; b++)
            if (ui.shown[b]) draw_button(c, b);
        ui.dirty = 0;
        return; /* the small pictures make it whole again */
    }
    ui.drawn = pixels;
    ui.w = w;
    ui.h = h;
    layout();
    int rail = px(212), left = ui.area.x + rail;
    fill_rect(c, (Rect){0, 0, w, h}, ui.c.back);
    if (ui.narrow) {
        int foot = ui.area.y + ui.area.h - px(58);
        fill_rect(c, (Rect){0, 0, w, ui.area.y + px(52)}, ui.c.rail);
        fill_rect(c, (Rect){0, ui.area.y + px(52), w, 1}, ui.c.line);
        if (ui.buttons[B_HOME].y == foot) fill_rect(c, (Rect){0, foot, w, h - foot}, ui.c.rail);
    } else {
        fill_rect(c, (Rect){0, 0, left - 1, h}, ui.c.rail);
        fill_rect(c, (Rect){left - 1, 0, 1, h}, ui.c.line);
    }

    /* the name, with its box */
    Rect mark = {ui.area.x + px(16), ui.area.y + px(20), px(44), px(44)};
    if (ui.narrow) mark = (Rect){ui.area.x + px(12), ui.area.y + px(9), px(34), px(34)};
    if (sizeof(logo) == 96 * 96 * 4) picture_round(c, mark, px(11), logo, 96);
    if (ui.narrow) {
        int x = mark.x + mark.w + px(10), low = ui.hero.h == 0;
        /* with no room for the rest, what is open is said here */
        line_in(c, FACE_BOLD, px(low ? 15 : 19), low ? verdict_tone() : ui.c.text, (Rect){x, mark.y, ui.buttons[ui.buttons[B_HOME].y < mark.y + mark.h ? B_HOME : B_LANGUAGE].x - x - px(6), mark.h}, low ? seen_header() : "Kebitx");
    } else {
        line_in(c, FACE_BOLD, px(20), ui.c.text, (Rect){mark.x + px(56), mark.y, rail - px(76), mark.h}, "Kebitx");
    }

    if (ui.path_rect.h) draw_edit(c, ui.path_rect, &ui.path_box, ICON_FOLDER, T("Type or paste the path of a pack, a world, a mod or a mods folder"), ui.focus == FOCUS_PATH, "");
    if (ui.hero.h) draw_hero(c);
    if (ui.watch.at.h > 0) {
        MonitorLook look = monitor_look();
        monitor_draw(c, ui.watch.at, &look);
    }
    for (int i = 0; i < TILES; i++)
        if (ui.tiles[i].h) draw_chip(c, i);
    if (ui.filter_rect.h) {
        char count[64] = "";
        if (ui.view_count != row_total()) snprintf(count, sizeof(count), "%zu / %zu", ui.view_count, row_total());
        draw_edit(c, ui.filter_rect, &ui.filter, ICON_SEARCH, T("Filter the list"), ui.focus == FOCUS_FILTER, count);
    }
    if (!ui.cards) draw_list(c);
    draw_detail(c);
    for (int b = 0; b < BUTTONS; b++)
        if (ui.shown[b]) draw_button(c, b);
    draw_tip(c);
    if (ui.asking) draw_question(c);
    ui.dirty = 0;
}

/* ---------- what people do ---------- */

static int button_at(int x, int y) {
    for (int b = 0; b < BUTTONS; b++)
        if (ui.shown[b] && inside(ui.buttons[b], x, y)) return b;
    return -1;
}

static int tile_at(int x, int y) {
    for (int i = 0; i < TILES; i++)
        if (inside(ui.tiles[i], x, y)) return i;
    return -1;
}

static long row_at(int x, int y) {
    if (!inside(ui.rows, x, y) || ui.busy) return -1;
    long line = ui.top + (y - ui.rows.y + ui.slide) / row_height(), column = as_pictures() ? (x - ui.rows.x - px(4)) / cell_wide() : 0;
    if (column < 0 || column >= columns()) return -1;
    long row = line * columns() + column;
    return row < (long)ui.view_count ? row : -1;
}

static Edit *edit_at(int x, int y) { return inside(ui.path_rect, x, y) ? &ui.path_box : inside(ui.filter_rect, x, y) ? &ui.filter : NULL; }

/* The place in a box's text that is nearest to `x`. */
static size_t caret_at(const Edit *e, int x) {
    Rect r = e == &ui.filter ? ui.filter_rect : ui.path_rect;
    size_t from = edit_from(e), at = from;
    int want = x - r.x - px(38), was = 0;
    while (e->text[at]) {
        size_t next = at + 1;
        while (((unsigned char)e->text[next] & 0xC0) == 0x80) next++;
        int now = text_width(FACE_REGULAR, px(14), e->text + from, next - from);
        if (want < (was + now) / 2) break;
        was = now;
        at = next;
    }
    return at;
}

static void pull_bar(int y) {
    ui.top = (long)((long long)(y - ui.rows.y) * (long long)line_total() / (ui.rows.h ? ui.rows.h : 1)) - rows_shown() / 2;
    ui.slide = 0;
    clamp_top();
    ui.dirty = 1;
}

/* From where it was taken to here. */
static void turn_view(int x, int y) {
    int flat = ui.stage.flat;
    double by = flat ? 1 : 0.45 / (ui.scale > 0 ? ui.scale : 1);
    ui.stage.from[flat].turn += (x - ui.stage.x) * by;
    ui.stage.from[flat].tilt += (y - ui.stage.y) * by;
    if (!flat && ui.stage.from[0].tilt > 90) ui.stage.from[0].tilt = 90;
    if (!flat && ui.stage.from[0].tilt < -90) ui.stage.from[0].tilt = -90;
    ui.stage.x = x;
    ui.stage.y = y;
    ui.stage.moved = ui.stage.stale = ui.dirty = 1;
}

/* Up, down or to a side, by so many pixels: the model stays under the pointer. */
static void slide_view(double right, double down) {
    int flat = ui.stage.flat;
    if (flat) {
        ui.stage.from[1].turn += right;
        ui.stage.from[1].tilt += down;
    } else {
        View *both[] = {ui.stage.open, ui.stage.other};
        for (int i = 0; i < 2; i++)
            if (both[i]) ui.engine.view_slide(both[i], ui.stage.from[0].turn, ui.stage.from[0].tilt, ui.stage.from[0].zoom, right, down, ui.view_rect.w, ui.view_rect.h);
    }
    ui.stage.moved = ui.stage.stale = ui.dirty = 1;
}

/* To the moment under `x`. */
static void pull_time(int x) {
    Rect t = ui.time_rect;
    if (ui.stage.now < 0 || t.w <= 0 || ui.stage.moves[ui.stage.now].length <= 0) return;
    double part = (double)(x - t.x) / t.w;
    ui.stage.time = (part < 0 ? 0 : part > 1 ? 1 : part) * ui.stage.moves[ui.stage.now].length;
    /* the very end of what begins again is its beginning */
    if (part >= 1 && ui.stage.moves[ui.stage.now].repeats) ui.stage.time -= 0.001;
    ui.stage.playing = 0;
    put_view();
    ui.dirty = 1;
}

/* Nearer or farther, to the place pointed at. */
static void zoom_view(int x, int y, double by) {
    int flat = ui.stage.flat;
    double was = ui.stage.from[flat].zoom, now = was * by, most = flat ? 60 : 24;
    now = now > most ? most : now < 0.4 ? 0.4 : now;
    double dx = x - (ui.view_rect.x + ui.view_rect.w / 2.0), dy = y - (ui.view_rect.y + ui.view_rect.h / 2.0);
    ui.stage.from[flat].zoom = now;
    if (flat) {
        dx -= ui.stage.from[1].turn;
        dy -= ui.stage.from[1].tilt;
    } else if (now < was) {
        dx = dy = 0; /* going away, what is looked at stays */
    }
    slide_view(dx * (1 - now / was), dy * (1 - now / was));
}

int ui_grab(int x, int y) {
    if (ui.asking || !ui.stage.open || !inside(ui.view_rect, x, y)) return 0;
    ui.stage.x = x;
    ui.stage.y = y;
    ui.pulling = PULL_SLIDE;
    ui.dirty = 1;
    return 1;
}

void ui_pinch(int x, int y, double wide, int first) {
    if (first) ui.finger.pinching = ui_grab(x, y) && wide > 0;
    ui.pulling = PULL_NOTHING;
    if (!ui.finger.pinching || wide <= 0 || !ui.stage.open) return;
    if (!first) {
        slide_view(x - ui.stage.x, y - ui.stage.y);
        zoom_view(x, y, wide / ui.finger.wide);
    }
    ui.stage.x = x;
    ui.stage.y = y;
    ui.finger.wide = wide;
}

void ui_mouse_move(int x, int y) {
    ui.mouse_x = x;
    ui.mouse_y = y;
    if (ui.pulling == PULL_BAR) {
        pull_bar(y);
        return;
    }
    if (ui.pulling == PULL_TEXT) {
        Edit *e = ui.focus == FOCUS_FILTER ? &ui.filter : &ui.path_box;
        e->caret = caret_at(e, x);
        ui.dirty = 1;
        return;
    }
    if (ui.pulling == PULL_TIME) {
        pull_time(x);
        return;
    }
    if (ui.pulling == PULL_VIEW) {
        turn_view(x, y);
        return;
    }
    if (ui.pulling == PULL_SLIDE) {
        if (ui.stage.open) slide_view(x - ui.stage.x, y - ui.stage.y);
        ui.stage.x = x;
        ui.stage.y = y;
        return;
    }
    int hot = -1, tile = -1, empty = 0, item = -1, reply = 0;
    long row = -1;
    if (ui.asking) {
        for (int i = 0; i < ui.item_count; i++)
            if (inside(ui.item_rects[i], x, y)) item = i;
        reply = inside(ui.yes, x, y) ? 1 : inside(ui.no, x, y) ? 2 : 0;
    } else {
        hot = button_at(x, y);
        tile = hot < 0 ? tile_at(x, y) : -1;
        row = ui.system.touch ? -1 : row_at(x, y);
        empty = !ui.system.touch && empty_home() && inside(ui.list, x, y);
    }
    if (inside(ui.watch.at, x, y)) ui.dirty = 1; /* what it was at that time */
    if (hot == ui.hot && tile == ui.hot_tile && row == ui.hot_row && empty == ui.hot_empty && item == ui.hot_item && reply == ui.hot_answer) return;
    if (hot != ui.hot) ui.copied = 0;
    ui.hot = hot;
    ui.hot_tile = tile;
    ui.hot_row = row;
    ui.hot_empty = empty;
    ui.hot_item = item;
    ui.hot_answer = reply;
    ui.dirty = 1;
}

void ui_mouse_up(int x, int y) {
    if (!ui.pulling) return;
    if (ui.pulling == PULL_SLIDE && x >= 0) ui_mouse_move(x, y);
    ui.pulling = PULL_NOTHING;
    ui.dirty = 1;
    ui_mouse_move(x, y);
}

UiCursor ui_cursor(void) {
    if (ui.pulling == PULL_SLIDE) return CURSOR_MOVE;
    if (ui.asking) return ui.hot_item >= 0 || ui.hot_answer ? CURSOR_HAND : CURSOR_ARROW;
    if (ui.hot >= 0) return button_off(ui.hot) ? CURSOR_ARROW : CURSOR_HAND;
    if (ui.hot_tile >= 0 || ui.hot_empty || ui.pulling == PULL_VIEW || ui.pulling == PULL_TIME || inside(ui.view_rect, ui.mouse_x, ui.mouse_y) || inside(ui.time_rect, ui.mouse_x, ui.mouse_y) || say_at(ui.mouse_x, ui.mouse_y) >= 0 || inside(ui.stage.more, ui.mouse_x, ui.mouse_y)) return CURSOR_HAND;
    return edit_at(ui.mouse_x, ui.mouse_y) ? CURSOR_TEXT : CURSOR_ARROW;
}

static void press_tile(int i) {
    ui.tile = ui.tile == i ? 0 : i;
    rebuild_view();
    if (!ui.home) set_detail(ui.inspecting ? ui.details : NULL);
}

void ui_mouse_down(int x, int y, uint32_t time) {
    ui.dirty = 1;
    ui.keyed = 0;
    ui.pulling = PULL_NOTHING;
    if (ui.asking) {
        for (int i = 0; i < ui.item_count; i++) {
            if (!inside(ui.item_rects[i], x, y)) continue;
            ui.item = i;
            answer(1); /* one click chooses, as in a menu */
            return;
        }
        if (inside(ui.yes, x, y)) answer(1);
        else if (inside(ui.no, x, y) || (ui.item_count && !inside(ui.ask_card, x, y))) answer(0);
        return;
    }
    if (ui.focus == FOCUS_BUTTON) ui.focus = FOCUS_LIST;
    int b = button_at(x, y), soon = time - ui.last_click < 450;
    if (b >= 0) {
        if (!button_off(b)) press(b);
        return;
    }
    Edit *e = edit_at(x, y);
    if (e) {
        Focus to = e == &ui.path_box ? FOCUS_PATH : FOCUS_FILTER;
        int twice = soon && ui.focus == to;
        ui.focus = to;
        e->caret = e->anchor = ui.system.touch ? strlen(e->text) : caret_at(e, x);
        if (twice) e->anchor = 0, e->caret = strlen(e->text);
        else if (!ui.system.touch) ui.pulling = PULL_TEXT;
        ui.last_click = time;
        ui.last_row = -1;
        keyboard(1);
        return;
    }
    keyboard(0);
    if (say_at(x, y) >= 0) {
        say_other(say_at(x, y));
        return;
    }
    if (ui.stage.more.w && inside(ui.stage.more, x, y)) {
        ask(ASK_SAYS, T("What is it doing?"), NULL);
        for (int i = 0; i < ui.stage.say_count; i++) {
            char number[16], words[128];
            snprintf(number, sizeof(number), "%d", i);
            snprintf(words, sizeof(words), "%s%s", ui.stage.says[i].value != 0 ? "\xE2\x97\x8F " : "", say_words(i));
            add_item(words, number);
        }
        return;
    }
    if (inside(ui.time_rect, x, y)) {
        if (!ui.system.touch) ui.pulling = PULL_TIME;
        pull_time(x);
        return;
    }
    if (inside(ui.view_rect, x, y)) {
        if (soon && ui.last_row == -2) {
            if (ui.system.touch) zoom_view(x, y, 2);
            else look_from_front(ui.stage.flat); /* twice: as it was */
        }
        ui.last_row = -2;
        ui.last_click = time;
        ui.stage.x = x;
        ui.stage.y = y;
        if (!ui.system.touch) ui.pulling = PULL_VIEW;
        return;
    }
    int tile = tile_at(x, y);
    if (tile >= 0) {
        press_tile(tile);
        return;
    }
    if (!inside(ui.list, x, y)) return;
    ui.focus = FOCUS_LIST;
    if (empty_home()) {
        press(B_FOLDER);
        return;
    }
    if (!ui.system.touch && x > ui.rows.x + ui.rows.w - px(14) && line_total() > rows_shown()) {
        ui.pulling = PULL_BAR;
        pull_bar(y);
        return;
    }
    long row = row_at(x, y);
    if (row < 0) return;
    int twice = ui.system.touch || (row == ui.last_row && soon);
    ui.last_row = row;
    ui.last_click = time;
    choose_row(row);
    if (twice) {
        ui.last_row = -1;
        activate_row(row);
    }
}

/* Another of what there is to choose from. */
static void move_item(int by) {
    int to = ui.item + by;
    ui.item = to < 0 || !ui.item_count ? 0 : to >= ui.item_count ? ui.item_count - 1 : to;
    ui.dirty = 1;
}

void ui_wheel(int x, int y, int steps) {
    if (ui.asking) {
        move_item(steps);
        return;
    }
    if (inside(ui.view_rect, x, y)) {
        zoom_view(x, y, steps < 0 ? 1.2 : 1 / 1.2);
        return;
    }
    if (inside(ui.detail_rect, x, y)) {
        ui.detail_top += steps * 2;
        long most = ui.detail_lines - (ui.detail_rect.h - ui.view_rect.h - ui.moves_rect.h - ui.fix_rect.h - px(24)) / detail_line();
        if (ui.detail_top > most) ui.detail_top = most;
        if (ui.detail_top < 0) ui.detail_top = 0;
    } else {
        ui.top += as_pictures() ? steps : steps * 3;
        ui.slide = 0;
        clamp_top();
        if (!ui.system.touch) ui_mouse_move(x, y); /* another row is under it now */
    }
    ui.dirty = 1;
}

/* Moves what is under the finger by pixels: the list, or the text of what is chosen. */
static void scroll_by(float pixels) {
    int tall = ui.finger.detail ? detail_line() * 2 : 1;
    ui.finger.rest += pixels;
    int whole = (int)(ui.finger.rest / (float)tall);
    if (!whole) return;
    ui.finger.rest -= (float)(whole * tall);
    if (ui.finger.detail) {
        ui_wheel(ui.detail_rect.x, ui.detail_rect.y + ui.detail_rect.h - 1, whole);
    } else {
        long at = ui.top * row_height() + ui.slide + whole, most = line_total() * row_height() - ui.rows.h;
        if (at >= most) at = most, ui.finger.speed = 0;
        if (at <= 0) at = 0, ui.finger.speed = 0;
        ui.top = at / row_height();
        ui.slide = (int)(at % row_height());
        ui.dirty = 1;
    }
}

void ui_finger(int x, int y, uint32_t time, FingerStep step) {
    if (step == FINGER_DOWN) {
        ui.finger.down = 1;
        ui.finger.dragging = ui.finger.speed != 0; /* it stops what was moving, and is no tap */
        ui.finger.speed = ui.finger.rest = 0;
        ui.finger.x = ui.finger.from_x = x;
        ui.finger.y = ui.finger.from_y = y;
        ui.finger.time = time;
        ui.finger.detail = inside(ui.detail_rect, x, y);
        ui.finger.moment = inside(ui.time_rect, x, y) && !ui.asking;
        ui.finger.view = inside(ui.view_rect, x, y) && !ui.asking;
        ui.stage.x = x;
        ui.stage.y = y;
        ui_mouse_move(x, y);
        return;
    }
    if (!ui.finger.down) return;
    if (step == FINGER_MOVE) {
        int dx = x - ui.finger.from_x, dy = y - ui.finger.from_y, slack = px(9);
        if (!ui.finger.dragging && (dx > slack || dx < -slack || dy > slack || dy < -slack)) {
            ui.finger.dragging = 1;
            ui.finger.y = y;
            ui_mouse_move(-1, -1);
        }
        if (ui.finger.dragging && ui.asking && ui.item_count) {
            int rows = (ui.finger.y - y) / tall_of(38);
            if (rows) move_item(rows), ui.finger.y -= rows * tall_of(38);
        }
        if (!ui.finger.dragging || ui.asking) return;
        if (ui.finger.moment) {
            pull_time(x);
            ui.finger.speed = 0;
            return;
        }
        if (ui.finger.view) {
            turn_view(x, y);
            ui.finger.speed = 0;
            return;
        }
        uint32_t passed = time - ui.finger.time;
        float moved = (float)(ui.finger.y - y);
        if (passed) ui.finger.speed = ui.finger.speed * 0.5f + moved / (float)passed * 0.5f;
        ui.finger.y = y;
        ui.finger.time = time;
        float speed = ui.finger.speed;
        scroll_by(moved);
        ui.finger.speed = speed;
        return;
    }
    ui.finger.down = 0;
    ui_mouse_move(-1, -1);
    /* held on a box: what was copied goes in it */
    int held = step == FINGER_UP && !ui.finger.dragging && time - ui.finger.time > 500 && edit_at(x, y);
    /* held still before it was lifted: it stays there */
    if (step == FINGER_LOST || time - ui.finger.time > 80 || !ui.finger.dragging) ui.finger.speed = 0;
    if (step == FINGER_UP && !ui.finger.dragging) ui_mouse_down(ui.finger.from_x, ui.finger.from_y, time);
    if (held && !ui.asking) ui.system.paste();
}

static int scrolling(void) { return !ui.finger.down && ui.finger.speed != 0; }

/* It is seen moving: nothing is over it, and it is not being looked at as an image. */
static int showing(void) { return ui.stage.playing && has_time() && !ui.asking && !ui.busy && ui.view_rect.h > 0; }

int ui_wait(void) {
    if (scrolling()) return 16;
    /* a texture changes with the game's ticks; a model, as often as it can be seen */
    if (showing()) return ui.stage.now >= 0 ? 16 : 50;
    if (ui_loading()) return 16;
    return ui.busy ? 60 : ui.watch.open ? 500 : 0;
}

int ui_back(void) {
    ui.dirty = 1;
    if (ui.asking) {
        answer(0);
    } else if (ui.watch.open) {
        if (has_button(B_BACK)) watch_open(0);
        else go_home();
    } else if (ui.focus != FOCUS_LIST) {
        ui.focus = FOCUS_LIST;
        keyboard(0);
    } else if (ui.browsing) {
        char was[4096];
        snprintf(was, sizeof(was), "%s", ui.folder);
        browse_up();
        if (strcmp(was, ui.folder) == 0 || (ui.system.home && strcmp(was, ui.system.home) == 0)) leave_browsing();
    } else if (ui.busy) {
        if (!can_stop(ui.running)) return 0;
        press(B_CANCEL);
    } else if (ui.path) {
        go_home();
    } else {
        return 0;
    }
    return 1;
}

void ui_area(int x, int y, int w, int h) {
    Rect a = {x, y, w, h};
    if (ui.area_known && memcmp(&a, &ui.area, sizeof(a)) == 0) return;
    ui.area = a;
    ui.area_known = w > 0 && h > 0;
    ui.dirty = 1;
}

void ui_scale(float scale) {
    ui.scale = scale;
    ui.slide = 0;
    ui.dirty = 1;
}

void ui_awake(void) {
    if (strcmp(ui.theme, "system") == 0) apply_theme("system");
    if (ui.ready && ui.home && !ui.busy && ui.system.access && ui.locked == ui.system.access(0)) go_home();
    ui.dirty = 1;
}

uint32_t ui_edge_color(void) { return ui.c.rail; }
int ui_is_dark(void) { return (ui.c.back & 0xFF) < 128; }
const char *ui_tr(const char *english) { return T(english); }

static size_t before(const Edit *e, size_t at) {
    while (at > 0 && ((unsigned char)e->text[--at] & 0xC0) == 0x80) {}
    return at;
}
static size_t after(const Edit *e, size_t at) {
    if (e->text[at]) at++;
    while (((unsigned char)e->text[at] & 0xC0) == 0x80) at++;
    return at;
}

static Edit *edit_in_focus(void) { return ui.focus == FOCUS_PATH ? &ui.path_box : ui.focus == FOCUS_FILTER ? &ui.filter : NULL; }

/* What is between two places of a box's text goes, and something else takes its place. */
static void edit_put(Edit *e, size_t from, size_t to, const char *text, size_t n) {
    size_t have = strlen(e->text);
    if (have - (to - from) + n >= sizeof(e->text)) return;
    memmove(e->text + from + n, e->text + to, have - to + 1);
    memcpy(e->text + from, text, n);
    e->caret = e->anchor = from + n;
    if (e == &ui.filter) rebuild_view();
    ui.dirty = 1;
}

static size_t selected_from(const Edit *e) { return e->anchor < e->caret ? e->anchor : e->caret; }
static size_t selected_to(const Edit *e) { return e->anchor < e->caret ? e->caret : e->anchor; }

/* While a path is typed, the first folder or file it may be is put after the caret, selected: going on
 * typing writes over it, and End takes it. */
static struct {
    const char *part;
    size_t size;
    int exact;
    char best[1024];
} completing;

static void complete_with(void *to, const char *name, int is_folder) {
    (void)to;
    (void)is_folder;
    size_t i = 0;
    while (i < completing.size && name[i] && lower(name[i]) == lower(completing.part[i])) i++;
    if (i < completing.size) return;
    if (!name[i]) completing.exact = 1;
    if (strlen(name) < sizeof(completing.best) && (!completing.best[0] || strcmp(name, completing.best) < 0)) strcpy(completing.best, name);
}

static void complete_path(Edit *e) {
    const char *part = last_name(e->text);
    size_t start = (size_t)(part - e->text), n = strlen(e->text);
    /* at the end of a name in a folder of this computer: asking another one could take long */
    if (ui.system.touch || e->caret != n || !start || !*part || part[strlen(part) - 1] == '/' || part[strlen(part) - 1] == '\\') return;
    if ((e->text[0] == '\\' || e->text[0] == '/') && e->text[1] == e->text[0]) return;
    char folder[4096];
    snprintf(folder, sizeof(folder), "%.*s", (int)start, e->text);
    completing.part = part;
    completing.size = strlen(part);
    completing.exact = 0;
    completing.best[0] = '\0';
    if (ui.system.list(folder, complete_with, NULL) != 0 || completing.exact || !completing.best[0]) return;
    size_t more = strlen(completing.best) - completing.size;
    if (n + more >= sizeof(e->text)) return;
    memcpy(e->text + n, completing.best + completing.size, more + 1);
    e->anchor = n + more;
}

void ui_text(const char *utf8, size_t bytes) {
    Edit *e = edit_in_focus();
    if (bytes == 1 && utf8[0] == ' ' && !e) { /* as on any button */
        if (ui.asking || ui.focus == FOCUS_BUTTON) ui_key(KEY_ENTER, 0, 0, 0);
        return;
    }
    if (!e || ui.asking) return;
    char clean[4096];
    size_t n = 0;
    /* one line: what is pasted ends at its first */
    for (size_t i = 0; i < bytes && n + 1 < sizeof(clean) && utf8[i] != '\n' && utf8[i] != '\r'; i++)
        if ((unsigned char)utf8[i] >= 32 && utf8[i] != 127) clean[n++] = utf8[i];
    if (n) edit_put(e, selected_from(e), selected_to(e), clean, n);
    if (n && bytes <= 4 && e == &ui.path_box) complete_path(e); /* typed, not pasted */
}

/* ---------- the keyboard's way through the window ---------- */

enum { STOP_PATH = 1000, STOP_FILTER, STOP_LIST };
#define STOPS_MOST 128

/* All there is to stop on, in the order of reading. */
static int all_stops(int stops[STOPS_MOST]) {
    int n = 0, order[BUTTONS];
    for (int b = B_HOME; b <= nav_last(); b++) stops[n++] = b;
    if (ui.path_rect.h) stops[n++] = STOP_PATH;
    if (ui.shown[B_ANALYSE]) stops[n++] = B_ANALYSE;
    int count = bar_order(order);
    for (int i = 0; i < count; i++)
        if (ui.shown[order[i]]) stops[n++] = order[i];
    for (int b = B_SOLID; b <= B_MOVES; b++)
        if (ui.shown[b]) stops[n++] = b;
    for (int i = 0; i < ui.stage.say_count; i++)
        if (ui.stage.says[i].at.w) stops[n++] = STOP_SAYS + i;
    for (int i = 0; i < TILES; i++)
        if (ui.tiles[i].h) stops[n++] = BUTTONS + i;
    for (int b = B_GROUP; b <= B_SPAN_LAST; b++)
        if (ui.shown[b]) stops[n++] = b;
    if (ui.shown[B_GRID]) stops[n++] = B_GRID;
    if (ui.filter_rect.h) stops[n++] = STOP_FILTER;
    if (!ui.cards && ui.list.h) stops[n++] = STOP_LIST;
    stops[n++] = B_LANGUAGE;
    stops[n++] = B_THEME;
    return n;
}

static void stop_on(int stop) {
    ui.focus = stop == STOP_PATH ? FOCUS_PATH : stop == STOP_FILTER ? FOCUS_FILTER : stop == STOP_LIST ? FOCUS_LIST : FOCUS_BUTTON;
    ui.focus_id = ui.focus == FOCUS_BUTTON ? stop : -1;
    Edit *e = edit_in_focus();
    if (e) e->anchor = 0, e->caret = strlen(e->text);
}

static void next_stop(int back) {
    int stops[STOPS_MOST], n = all_stops(stops), at = -1;
    int now = ui.focus == FOCUS_PATH ? STOP_PATH : ui.focus == FOCUS_FILTER ? STOP_FILTER : ui.focus == FOCUS_LIST ? STOP_LIST : ui.focus_id;
    for (int i = 0; i < n; i++)
        if (stops[i] == now) at = i;
    for (int tries = 0; tries < n; tries++) {
        at = back ? (at <= 0 ? n - 1 : at - 1) : (at + 1) % n;
        if (stops[at] >= BUTTONS || !button_off(stops[at])) break;
    }
    ui.keyed = 1;
    stop_on(stops[at]);
}

static void press_stop(int stop) {
    if (stop >= STOP_SAYS) say_other(stop - STOP_SAYS);
    else if (stop >= BUTTONS && stop < BUTTONS + TILES) press_tile(stop - BUTTONS);
    else if (stop >= 0 && stop < BUTTONS && ui.shown[stop] && !button_off(stop)) press(stop);
}

static void copy_chosen(void) {
    if (ui.chosen < 0 || (size_t)ui.chosen >= ui.view_count) return;
    size_t i = ui.view[ui.chosen];
    if (ui.home || !ui.detail) {
        ui.system.copy(ui.home ? ui.places[i].path : row_text(i));
        return;
    }
    /* all that is said of it, without the marks of its lines */
    char *plain = copy_of(ui.detail), *to = plain;
    for (const char *p = plain; p && *p; p++)
        if (*p == '\n' || (unsigned char)*p >= 32) *to++ = *p;
    if (!plain) return;
    *to = '\0';
    ui.system.copy(plain);
    free(plain);
}

void ui_key(int key, char letter, int control, int shift) {
    ui.dirty = 1;
    if (ui.asking) {
        if (key == KEY_ESCAPE) answer(0);
        else if (key == KEY_ENTER) answer(!ui.on_no);
        else if (key == KEY_UP && ui.item > 0) ui.item--;
        else if (key == KEY_DOWN && ui.item + 1 < ui.item_count) ui.item++;
        else if ((key == KEY_TAB || key == KEY_LEFT || key == KEY_RIGHT) && ui.asking != ASK_TOLD) ui.on_no = !ui.on_no;
        return;
    }
    if (ui.watch.open && (key == KEY_ESCAPE || key == KEY_F5 || (key != KEY_TAB && key != KEY_FRONT && key != KEY_LETTER && ui.focus != FOCUS_BUTTON))) {
        if (key == KEY_ESCAPE) press(has_button(B_BACK) ? B_BACK : B_HOME);
        return;
    }
    Edit *e = edit_in_focus();
    if (control && ui.stage.open && ui.view_rect.h && key >= KEY_LEFT && key <= KEY_DOWN && !e) { /* the model, with the arrows */
        int step = px(24);
        slide_view(key == KEY_LEFT ? -step : key == KEY_RIGHT ? step : 0, key == KEY_UP ? -step : key == KEY_DOWN ? step : 0);
        return;
    }
    if (key == KEY_LETTER && control) {
        if (letter == 'o') press(shift ? B_FILE : B_FOLDER);
        else if (letter == 'l' && ui.path_rect.h) stop_on(STOP_PATH);
        else if (letter == 'f' && ui.filter_rect.h) stop_on(STOP_FILTER);
        else if (letter == 'v') ui.system.paste();
        else if (letter == 'a' && e) e->anchor = 0, e->caret = strlen(e->text);
        else if ((letter == 'c' || letter == 'x') && e && e->anchor != e->caret) {
            char part[4096];
            snprintf(part, sizeof(part), "%.*s", (int)(selected_to(e) - selected_from(e)), e->text + selected_from(e));
            ui.system.copy(part);
            if (letter == 'x') edit_put(e, selected_from(e), selected_to(e), "", 0);
        } else if (letter == 'c' && !e) copy_chosen();
        return;
    }
    if (key == KEY_F5) {
        if (!ui.browsing) analyse_typed();
        return;
    }
    if (key == KEY_FRONT) {
        go_home();
        return;
    }
    if (key == KEY_TAB) {
        next_stop(shift);
        return;
    }
    if (key == KEY_ESCAPE) {
        if (e == &ui.filter && e->text[0]) edit_put(e, 0, strlen(e->text), "", 0);
        else if (ui.browsing) leave_browsing();
        else if (ui.busy && can_stop(ui.running)) press(B_CANCEL);
        return;
    }
    if (ui.focus == FOCUS_BUTTON && key == KEY_ENTER) {
        press_stop(ui.focus_id);
        return;
    }
    if (e && key != KEY_UP && key != KEY_DOWN) {
        int some = e->anchor != e->caret;
        switch (key) {
        case KEY_LEFT: e->caret = some && !shift ? selected_from(e) : before(e, e->caret); break;
        case KEY_RIGHT: e->caret = some && !shift ? selected_to(e) : after(e, e->caret); break;
        case KEY_HOME: e->caret = 0; break;
        case KEY_END: e->caret = strlen(e->text); break;
        case KEY_ENTER:
            if (e == &ui.path_box) {
                analyse_typed();
            } else if (ui.view_count) {
                ui.focus = FOCUS_LIST;
                choose_row(0);
            }
            return;
        case KEY_BACK: edit_put(e, some ? selected_from(e) : before(e, e->caret), selected_to(e), "", 0); return;
        case KEY_DELETE: edit_put(e, selected_from(e), some ? selected_to(e) : after(e, e->caret), "", 0); return;
        default: return;
        }
        if (!shift) e->anchor = e->caret;
        return;
    }
    if (key == KEY_UP || key == KEY_DOWN || key == KEY_PAGE_UP || key == KEY_PAGE_DOWN) ui.focus = FOCUS_LIST;
    switch (key) {
    case KEY_UP: choose_row(ui.chosen - columns()); break;
    case KEY_DOWN: choose_row(ui.chosen < 0 ? 0 : ui.chosen + columns()); break;
    case KEY_LEFT:
    case KEY_RIGHT:
        if (columns() > 1) choose_row(ui.chosen + (key == KEY_LEFT ? -1 : 1));
        break;
    case KEY_PAGE_UP: choose_row(ui.chosen - rows_shown() * columns()); break;
    case KEY_PAGE_DOWN: choose_row(ui.chosen + rows_shown() * columns()); break;
    case KEY_HOME: choose_row(0); break;
    case KEY_END: choose_row((long)ui.view_count - 1); break;
    case KEY_ENTER: activate_row(ui.chosen); break;
    case KEY_BACK:
        if (ui.browsing) browse_up();
        break;
    default: break;
    }
}

/* ---------- what there is, for who cannot see it ---------- */

static int add_part(UiPart *out, int n, int most, UiPart p, Rect r) {
    if (n >= most || r.w <= 0 || r.h <= 0) return n;
    p.x = r.x, p.y = r.y, p.w = r.w, p.h = r.h;
    if (!p.name) p.name = "";
    if (!p.more) p.more = "";
    out[n] = p;
    return n + 1;
}

/* Its words, good until the window changes. */
static const char *say_part(int i) {
    static char words[SAYS_MOST][96];
    snprintf(words[i], sizeof(words[i]), "%s", say_words(i));
    return words[i];
}

int ui_parts(UiPart *out, int most) {
    int n = 0;
    if (ui.asking) {
        n = add_part(out, n, most, (UiPart){.kind = PART_TEXT, .name = ui.question, .more = ui.body}, ui.ask_card);
        for (int i = 0; i < ui.item_count; i++) n = add_part(out, n, most, (UiPart){.kind = PART_CHOICE, .id = i, .name = ui.items[i], .chosen = i == ui.item, .focused = i == ui.item}, ui.item_rects[i]);
        n = add_part(out, n, most, (UiPart){.kind = PART_ANSWER, .id = 1, .name = answer_label(1), .focused = !ui.item_count && !ui.on_no}, ui.yes);
        return add_part(out, n, most, (UiPart){.kind = PART_ANSWER, .id = 0, .name = answer_label(0), .focused = !ui.item_count && ui.on_no}, ui.no);
    }
    n = add_part(out, n, most, (UiPart){.kind = PART_TEXT, .name = seen_header(), .more = seen_summary()}, ui.hero);
    if (ui.watch.at.h > 0) { /* its lines, as the table says them */
        static char lines[WATCH_KINDS + 1][256];
        MonitorLook look = monitor_look();
        int rows = monitor_lines(&look, lines), tall = ui.watch.at.h / (rows ? rows : 1);
        for (int i = 0; i < rows; i++) n = add_part(out, n, most, (UiPart){.kind = PART_TEXT, .id = 2 + i, .name = lines[i]}, (Rect){ui.watch.at.x, ui.watch.at.y + i * tall, ui.watch.at.w, tall});
    }
    int stops[STOPS_MOST], count = all_stops(stops);
    for (int i = 0; i < count; i++) {
        int s = stops[i], here = ui.focus == FOCUS_BUTTON && ui.focus_id == s;
        if (s == STOP_PATH) {
            n = add_part(out, n, most, (UiPart){.kind = PART_EDIT, .id = s, .name = T("Type or paste the path of a pack, a world, a mod or a mods folder"), .more = ui.path_box.text, .focused = ui.focus == FOCUS_PATH}, ui.path_rect);
        } else if (s == STOP_FILTER) {
            n = add_part(out, n, most, (UiPart){.kind = PART_EDIT, .id = s, .name = T("Filter the list"), .more = ui.filter.text, .focused = ui.focus == FOCUS_FILTER}, ui.filter_rect);
        } else if (s == STOP_LIST) {
            for (long row = ui.top * columns(); row < (long)ui.view_count && row < (ui.top + rows_shown() + 1) * columns() && !ui.busy; row++) {
                size_t i_row = ui.view[row];
                Rect r = row_rect(row);
                n = add_part(out, n, most, (UiPart){.kind = PART_ROW, .id = (int)row, .name = row_text(i_row), .more = T(row_kind(i_row)), .chosen = row == ui.chosen, .focused = ui.focus == FOCUS_LIST && row == ui.chosen}, r);
            }
        } else if (s >= STOP_SAYS) {
            int k = s - STOP_SAYS;
            n = add_part(out, n, most, (UiPart){.kind = PART_BUTTON, .id = s, .name = say_part(k), .chosen = ui.stage.says[k].value != 0, .focused = here}, ui.stage.says[k].at);
        } else if (s >= BUTTONS) {
            n = add_part(out, n, most, (UiPart){.kind = PART_BUTTON, .id = s, .name = tile_label(s - BUTTONS), .chosen = ui.tile == s - BUTTONS, .focused = here}, ui.tiles[s - BUTTONS]);
        } else if (ui.shown[s]) {
            n = add_part(out, n, most, (UiPart){.kind = PART_BUTTON, .id = s, .name = button_words(s), .more = button_tip(s), .off = button_off(s), .focused = here}, ui.buttons[s]);
        }
    }
    return add_part(out, n, most, (UiPart){.kind = PART_TEXT, .id = 1, .name = ui.detail}, ui.detail_rect);
}

void ui_part_use(PartKind kind, int id) {
    ui.dirty = 1;
    if (ui.asking) {
        if (kind == PART_CHOICE && id >= 0 && id < ui.item_count) ui.item = id, answer(1);
        else if (kind == PART_ANSWER) answer(id);
    } else if (kind == PART_BUTTON) {
        press_stop(id);
    } else if (kind == PART_EDIT) {
        stop_on(id);
    } else if (kind == PART_ROW && id >= 0 && (size_t)id < ui.view_count) {
        choose_row(id);
        activate_row(id);
    }
}

void ui_tick(void) {
    watch_on();
    if (showing()) {
        double now = seconds_now(), by = now - ui.stage.clock;
        ui.stage.clock = now;
        /* the window was away, or its clock was set */
        move_on(by < 0 ? 0 : by > 0.25 ? 0.25 : by);
    }
    if (scrolling()) {
        float speed = ui.finger.speed;
        scroll_by(speed * 16);
        /* it wears off */
        if (ui.finger.speed != 0) ui.finger.speed = speed * 0.95f;
        if (ui.finger.speed < 0.02f && ui.finger.speed > -0.02f) ui.finger.speed = 0;
        ui.dirty = 1;
    }
    /* a few small pictures at a time: the window goes on answering */
    double began = seconds_now();
    for (const char *view; (view = missing_thumb()) && seconds_now() - began < 0.012;) {
        make_thumb(view, thumb_side());
        ui.dirty = 1;
    }
    if (!ui.busy) return;
    ui.phase++;
    ui.dirty = 1;
}

const char *ui_header(void) { return seen_header() ? seen_header() : ""; }
int ui_dirty(void) { return ui.dirty; }
int ui_busy(void) { return ui.busy; }

int ui_close(void) {
    if (!ui.busy) return 1;
    if (ui.running == JOB_APPLY || ui.running == JOB_UNDO) {
        /* a repair cut short would leave files half changed */
        ask(ASK_TOLD, T("A repair is running. It will finish in a moment."), NULL);
        return 0;
    }
    if (ui.running == JOB_BUILD) {
        ask(ASK_CLOSE, T("It is still building. Close anyway?"), T("What it was exporting may be left half done."));
        return 0;
    }
    if (ui.running == JOB_CONVERT) {
        /* half a world must not stay in the game: it stops first */
        press(B_CANCEL);
        ui.closing = 1;
        return 0;
    }
    return 1;
}

int ui_closing(void) { return ui.closing == 2 || (ui.closing == 1 && !ui.busy); }

/* ---------- start ---------- */

int ui_start(const System *system, const char *language, float scale) {
    ui.system = *system;
    ui.scale = scale;
    ui.hot = ui.hot_tile = ui.hot_item = ui.focus_id = ui.mouse_x = ui.mouse_y = -1;
    ui.hot_row = ui.chosen = ui.last_row = -1;
    ui.by_cause = 1;
    char theme[8] = "dark", code[8] = "";
    load_word("theme", theme, sizeof(theme));
    load_word("language", code, sizeof(code));
    char shape[16] = "pictures";
    load_word("gallery", shape, sizeof(shape));
    ui.grid = strcmp(shape, "list") != 0;
    apply_theme(theme);

    void *(*get)(const char *) = system->symbol;
    ui.engine.report = (ReportFn)get("kebitx_report_with_progress");
    ui.engine.world = (ReportFn)get("kebitx_world");
    ui.engine.gallery = (ReportFn)get("kebitx_gallery");
    ui.engine.view_open = (ViewOpenFn)get("kebitx_view_open");
    ui.engine.view_draw = (ViewDrawFn)get("kebitx_view_draw");
    ui.engine.view_moves = (ViewMovesFn)get("kebitx_view_animations");
    ui.engine.view_put = (ViewPutFn)get("kebitx_view_put");
    ui.engine.view_slide = (ViewSlideFn)get("kebitx_view_slide");
    ui.engine.repair_view = (RepairViewFn)get("kebitx_repair_view");
    ui.engine.plan_of = (TwoFn)get("kebitx_repair_plan_of");
    ui.engine.view_asks = (ViewMovesFn)get("kebitx_view_asks");
    ui.engine.view_say = (ViewSayFn)get("kebitx_view_say");
    ui.engine.view_close = (void (*)(View *))get("kebitx_view_close");
    ui.engine.plan = (OneFn)get("kebitx_repair_plan");
    ui.engine.undo = (OneFn)get("kebitx_repair_undo");
    ui.engine.convert_plan = (OneFn)get("kebitx_convert_plan");
    ui.engine.apply = (TwoFn)get("kebitx_repair_apply");
    ui.engine.package = (TwoFn)get("kebitx_package");
    ui.engine.build = (TwoFn)get("kebitx_build");
    ui.engine.convert = (WithFn)get("kebitx_convert");
    ui.engine.compare = (WithFn)get("kebitx_compare");
    ui.engine.places = (char *(*)(void))get("kebitx_places");
    ui.engine.string_free = (void (*)(char *))get("kebitx_string_free");
    ui.engine.set_language = (int (*)(const char *))get("kebitx_set_language");
    ui.engine.languages = (const char *(*)(void))get("kebitx_languages");
    ui.engine.tr = (const char *(*)(const char *))get("kebitx_tr");
    ui.ready = ui.engine.gallery && ui.engine.view_open && ui.engine.view_draw && ui.engine.view_moves && ui.engine.view_put && ui.engine.view_slide && ui.engine.repair_view && ui.engine.plan_of && ui.engine.view_asks && ui.engine.view_say && ui.engine.view_close && ui.engine.report && ui.engine.world && ui.engine.plan && ui.engine.undo && ui.engine.convert_plan && ui.engine.apply && ui.engine.package && ui.engine.build &&
               ui.engine.convert && ui.engine.compare && ui.engine.places && ui.engine.string_free && ui.engine.set_language && ui.engine.languages && ui.engine.tr;
    snprintf(ui.language, sizeof(ui.language), "en");
    if (!ui.ready) {
        say(T("The engine is missing"), T("The current kebitx library must be next to this program."), VERDICT_NOTHING);
        return -1;
    }
    apply_language(language ? language : "en");
    if (code[0]) apply_language(code);
    return 0;
}

void ui_force(const char *language, const char *theme) {
    if (language) apply_language(language);
    if (theme) apply_theme(theme);
}

void ui_step(char step, const char *other) {
    if (step == 's') choose_row(0);
    else if (step == 'M') watch_open(!ui.watch.open);
    else if (step == 'q' && ui.system.watch) { /* as if two minutes had gone by */
        for (int i = 119; i >= 0; i--) {
            Watch w;
            if (ui.system.watch(&w)) monitor_add(&w, seconds_now() - i);
        }
        watch_say();
    } else if (step == 'p') press(B_PREVIEW);
    else if (step == 'a' && ui.fingerprint) press(B_APPLY), answer(1);
    else if (step == 'u' && ui.backup) press(B_UNDO), answer(1);
    else if (step == 'w') press(B_WORLD);
    else if (step == 'g') press(B_GALLERY);
    else if (step == 'n') choose_row(ui.chosen + 1);
    else if (step == '2' && ui.stage.open) press(B_FLAT);
    else if (step == 'v' && ui.shown[B_PLAY]) press(B_PLAY);
    else if (step == 'V' && ui.shown[B_MOVES]) press(B_MOVES);
    else if (step == 'l' && ui.gallery) press(B_GRID);
    else if (step == 'z' && ui_grab(ui.view_rect.x + ui.view_rect.w / 2, ui.view_rect.y + ui.view_rect.h / 2)) /* as with the wheel pressed */
        ui_mouse_up(ui.view_rect.x + ui.view_rect.w / 2 + px(60), ui.view_rect.y + ui.view_rect.h / 2 - px(80));
    else if (step == 'r' && ui.shown[B_FIX]) press(B_FIX);
    else if (step == 'R') see_after(!ui.stage.after);
    else if (step == 'o') say_other(1);
    else if (step == 'x' && ui.stage.playing) move_on(0.3); /* as if so many seconds went by */
    else if (step == 'c') convert_it(0);
    else if (step == 'C') convert_it(1);
    else if (step == 'y') answer(1);
    else if (step == 'b') build_now(0);
    else if (step == 'B') build_now(1);
    else if (step == 'm' && other) start_job(JOB_COMPARE, ui.path, other, T("Comparing..."));
    else if (step == 'k' && other) start_job(JOB_PACKAGE, ui.path, other, T("Creating the package..."));
    else if (step == 'f') browse(BROWSE_FOLDER, T("Choose a pack, a world or a mods folder"));
    else if (step == 'l') press(B_LANGUAGE);
}
