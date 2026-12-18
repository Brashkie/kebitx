/* See ui.h. It shows what the engine says and decides nothing itself, as on Windows (win32.c). */
#include "ui.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "draw.h"
#include "report.h"

typedef int (*ProgressFn)(const char *, unsigned, unsigned, void *);
typedef char *(*ReportFn)(const char *, ProgressFn, void *);
typedef char *(*WithFn)(const char *, const char *, ProgressFn, void *);
typedef char *(*OneFn)(const char *);
typedef char *(*TwoFn)(const char *, const char *);

typedef enum { JOB_REPORT, JOB_PLAN, JOB_APPLY, JOB_UNDO, JOB_PLACES, JOB_PACKAGE, JOB_WORLD, JOB_CONVERT, JOB_COMPARE, JOB_BUILD } JobKind;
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
    char *what, *name, *path, *more;
} Place;

typedef struct {
    int count, is_problem;
    char *what, *fix, *places, *line;
} Cause;

typedef struct {
    char text[4096];
    size_t caret;
} Edit;

enum {
    B_HOME,
    B_FOLDER,
    B_FILE,
    B_LANGUAGE,
    B_THEME,
    B_ANALYSE,
    B_GROUP,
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
    B_BUILD,
    B_CANCEL,
    B_USE,
    B_BACK,
    B_ACCESS,
    BUTTONS
};
#define TILES 4

/* A question, or a list to choose from, over everything else. */
typedef enum { ASK_NOTHING, ASK_APPLY, ASK_UNDO, ASK_CONVERT, ASK_BASE, ASK_TARGET, ASK_TRUST, ASK_LANGUAGE, ASK_PACKAGE, ASK_CLOSE, ASK_TOLD } Asking;
typedef enum { BROWSE_NOTHING, BROWSE_FOLDER, BROWSE_FILE, BROWSE_BEFORE, BROWSE_PACKAGE } Browsing;
typedef enum { FOCUS_LIST, FOCUS_PATH, FOCUS_FILTER } Focus;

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

#define ITEMS_MOST 40
#define RECENT_MOST 6

static struct {
    System system;
    struct {
        ReportFn report, world;
        OneFn plan, undo, convert_plan;
        TwoFn apply, package, build;
        WithFn convert, compare;
        char *(*places)(void);
        void (*string_free)(char *);
        int (*set_language)(const char *);
        const char *(*languages)(void);
        const char *(*tr)(const char *);
    } engine;
    int ready;
    float scale;
    int w, h, dirty;
    Palette c;
    char theme[8], language[8];

    int busy, closing;
    JobKind running;
    int cancel; /* read and written as one, from both threads */
    unsigned step, steps;
    int phase;

    char *path, *opened, *package, *fingerprint, *backup, *made, *targets, *commands;
    int can_inspect, can_convert, can_compare;

    char *header, *summary, *detail, *details;
    Verdict verdict;
    int has_report, home, inspecting, converted, by_cause;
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

    Browsing browsing;
    char folder[4096];
    char *kept_header, *kept_summary;

    Asking asking;
    char *question, *body;
    char *items[ITEMS_MOST], *values[ITEMS_MOST];
    int item_count, item;
    char *pending; /* what the answer is about */
    Rect item_rects[ITEMS_MOST], yes, no, ask_card;

    Rect buttons[BUTTONS], tiles[TILES], path_rect, hero, filter_rect, list, rows, detail_rect, bar;
    int shown[BUTTONS], compact, hot;
    Rect area;
    int area_known, narrow, locked;
    int slide; /* how much of the first row is above the list, in pixels */
    struct {
        int down, dragging, x, y, from_x, from_y;
        uint32_t time;
        float speed, rest; /* pixels a millisecond, and what is left to move */
        int detail;        /* it moves the text below, not the list */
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
    if (use_causes()) return ui.causes[i].is_problem ? ui.row_label : "Does nothing";
    const Row *row = &ui.report.rows[i];
    return row->is_problem ? ui.row_label : row->is_dead ? "Does nothing" : "Note";
}

static const char *row_text(size_t i) {
    const char *text = place_rows() ? ui.places[i].name : use_causes() ? ui.causes[i].line : ui.report.rows[i].text;
    return text ? text : "";
}

static int row_tile(size_t i) {
    const char *what = row_kind(i);
    if (ui.browsing) return 0;
    if (ui.converted == 3) return strcmp(what, "New problem") == 0 || strcmp(what, "Pack gone") == 0 ? 1 : strcmp(what, "Fixed") == 0 ? 2 : 3;
    if (ui.converted == 2) return strcmp(what, "File converted") == 0 ? 1 : strcmp(what, "File to adapt") == 0 ? 2 : 3;
    if (ui.converted) return strncmp(what, "Block", 5) == 0 ? 1 : strncmp(what, "Entity", 6) == 0 ? 2 : 3;
    if (ui.inspecting) return strcmp(what, "Block") == 0 ? 1 : strcmp(what, "Entity") == 0 ? 2 : 3;
    if (ui.home) return strstr(what, "orld") ? 1 : strstr(what, "ehavior") ? 2 : strstr(what, "esource") ? 3 : 0;
    if (use_causes()) return ui.causes[i].is_problem ? 1 : 2;
    const Row *row = &ui.report.rows[i];
    return row->is_problem ? 1 : row->is_dead ? 2 : 3;
}

static const char *tile_label(int i) {
    static const char *const report[TILES] = {"All", "Problems", "Do nothing", "Notes"};
    static const char *const home[TILES] = {"All", "Worlds", "Behavior packs", "Resource packs"};
    static const char *const world[TILES] = {"All", "Block types", "Entity types", "Block entity types"};
    static const char *const converted[TILES] = {"All", "In blocks", "In entities", "In contents"};
    static const char *const pack[TILES] = {"All", "Converted", "To adapt", "To rebuild"};
    static const char *const compared[TILES] = {"All", "Fail now", "Fixed", "Other changes"};
    const char *const *of = ui.converted == 3 ? compared : ui.converted == 2 ? pack : ui.converted ? converted : ui.inspecting ? world : ui.home ? home : report;
    return T(of[i]);
}

static uint32_t tile_tone(int i) {
    if (i == 0) return ui.c.accent;
    if (ui.converted == 3) return i == 1 ? ui.c.bad : i == 2 ? ui.c.good : ui.c.alt;
    if (ui.converted == 2) return i == 1 ? ui.c.good : i == 2 ? ui.c.warn : ui.c.bad;
    if (ui.inspecting) return i == 1 ? ui.c.accent : i == 2 ? ui.c.good : ui.c.alt;
    if (ui.home) return i == 1 ? ui.c.alt : i == 2 ? ui.c.accent2 : ui.c.good;
    if (i == 1) return ui.tiles_known && ui.tile_counts[1] == 0 ? ui.c.good : ui.c.bad;
    return i == 2 ? ui.c.warn : ui.c.dim;
}

static void rebuild_view(void) {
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
    ui.chosen = -1;
    ui.top = ui.slide = 0;
    ui.finger.speed = 0;
    ui.dirty = 1;
}

static void refresh_list(void) {
    ui.tile = 0;
    ui.filter.text[0] = '\0';
    ui.filter.caret = 0;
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
    }
    free(ui.places);
    ui.places = NULL;
    ui.place_count = 0;
}

static void add_place(const char *what, const char *name, const char *path, const char *more) {
    if (ui.place_count % 64 == 0) {
        Place *grown = realloc(ui.places, (ui.place_count + 64) * sizeof(Place));
        if (!grown) return;
        ui.places = grown;
    }
    Place p = {copy_of(what), copy_of(name), copy_of(path), copy_of(more)};
    if (!p.what || !p.name || !p.path) {
        free(p.what);
        free(p.name);
        free(p.path);
        free(p.more);
        return;
    }
    ui.places[ui.place_count++] = p;
}

/* One note of the engine: what\tname\tpath, and perhaps \tmore, its lines apart by \x1f. */
static void add_note(char *note) {
    char *name = strchr(note, '\t'), *path = name ? strchr(name + 1, '\t') : NULL;
    if (!path) return;
    *name++ = '\0';
    *path++ = '\0';
    char *more = strchr(path, '\t');
    if (more) {
        *more++ = '\0';
        for (char *p = more; *p; p++)
            if (*p == '\x1f') *p = '\n';
    }
    if (strcmp(note, "Shortcut") == 0) {
        int slot = ui.shortcuts[0] ? 1 : 0;
        if (!ui.shortcuts[slot]) ui.shortcuts[slot] = copy_of(path);
        return;
    }
    char *amount = ui.home ? NULL : grouped(path);
    add_place(note, name, amount ? amount : path, more);
    free(amount);
}

static void forget_report(void) {
    ui.home = ui.inspecting = ui.converted = 0;
    ui.browsing = BROWSE_NOTHING;
    set(&ui.made, NULL);
    for (size_t i = 0; i < ui.cause_count; i++) {
        free(ui.causes[i].what);
        free(ui.causes[i].fix);
        free(ui.causes[i].places);
        free(ui.causes[i].line);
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
    ui.can_inspect = ui.can_convert = ui.can_compare = 0;
    set(&ui.targets, NULL);
    set(&ui.commands, NULL);
    set(&ui.opened, NULL);
    set(&ui.package, NULL);
}

static void say(const char *header, const char *summary, Verdict verdict) {
    set(&ui.header, header);
    set(&ui.summary, summary);
    ui.verdict = verdict;
    ui.dirty = 1;
}

/* The engine's causes: count\twhat\tfix\tplaces. */
static void keep_causes(void) {
    ui.causes = calloc(ui.report.cause_count + 1, sizeof(Cause));
    for (size_t i = 0; ui.causes && i < ui.report.cause_count; i++) {
        char *copy = copy_of(ui.report.causes[i].text);
        char *what = copy ? strchr(copy, '\t') : NULL, *fix = what ? strchr(what + 1, '\t') : NULL, *places = fix ? strchr(fix + 1, '\t') : NULL;
        if (places) {
            *what++ = '\0';
            *fix++ = '\0';
            *places++ = '\0';
            int count = atoi(copy);
            char *line = NULL;
            if (count > 1) {
                size_t room = strlen(what) + 32;
                line = malloc(room);
                if (line) snprintf(line, room, "%s  (%d)", what, count);
            } else {
                line = copy_of(what);
            }
            ui.causes[ui.cause_count++] = (Cause){count, ui.report.causes[i].is_problem, copy_of(what), copy_of(fix), copy_of(places), line};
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
    size_t dead = 0;
    for (size_t i = 0; i < r->row_count; i++) dead += r->rows[i].is_dead ? 1 : 0;
    char number[32];
    snprintf(number, sizeof(number), "%ld", r->broken);
    char *line = r->broken == 0 ? copy_of(T("OK: nothing proven broken")) : r->broken == 1 ? copy_of(T("1 problem")) : filled(T("{0} problems"), 1, number);
    snprintf(number, sizeof(number), "%zu", dead);
    char *extra = dead == 0 ? NULL : dead == 1 ? copy_of(T("1 that does nothing")) : filled(T("{0} that do nothing"), 1, number);
    size_t room = strlen(r->kind) + (line ? strlen(line) : 0) + (extra ? strlen(extra) : 0) + 8;
    char *head = malloc(room);
    if (head) snprintf(head, room, extra ? "%s: %s, %s" : "%s: %s%s", r->kind, line ? line : "", extra ? extra : "");
    say(head, r->summary, r->broken == 0 ? VERDICT_GOOD : VERDICT_BAD);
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
    say(head, ui.report.summary, VERDICT_NONE);
    free(head);
}

static void show_outcome(const char *json, const char *unreadable) {
    if (!keep_report(json, "New problem")) {
        say(unreadable, no_answer(), VERDICT_NOTHING);
        return;
    }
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
    if (r->compared) ui.converted = 3;
    if (r->package_file) {
        ui.converted = ui.place_count && strncmp(ui.places[0].what, "File ", 5) == 0 ? 2 : 1;
        set(&ui.made, r->package_file);
    }
    set(&ui.details, r->details);
    refresh_list();
    set_detail(ui.details);
    say(r->kind, r->summary, ui.converted == 3 && !r->kept ? VERDICT_BAD : VERDICT_GOOD);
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
        if (ui.system.list(lines[i], NULL, NULL) == 0 || (there = fopen(lines[i], "rb")) != NULL) add_place("Recent", last_name(lines[i]), lines[i], NULL);
        if (there) fclose(there);
    }
    Report r;
    if (json && report_parse(json, &r) == 0) {
        for (size_t i = 0; i < r.row_count; i++) add_note(r.rows[i].text);
        report_free(&r);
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
    case JOB_PLAN: json = ui.engine.plan(job->path); break;
    case JOB_APPLY: json = ui.engine.apply(job->path, job->other); break;
    case JOB_UNDO: json = ui.engine.undo(job->path); break;
    case JOB_PLACES: json = ui.engine.places(); break;
    case JOB_PACKAGE: json = ui.engine.package(job->path, job->other); break;
    case JOB_CONVERT: json = ui.engine.convert(job->path, job->other, on_progress, NULL); break;
    case JOB_COMPARE: json = ui.engine.compare(job->path, job->other, on_progress, NULL); break;
    case JOB_BUILD: json = ui.engine.build(job->path, job->other); break;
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

static int can_stop(JobKind kind) { return kind == JOB_REPORT || kind == JOB_WORLD || kind == JOB_CONVERT || kind == JOB_COMPARE; }

void ui_note(void *arg) {
    Note *note = arg;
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
    case JOB_CONVERT:
    case JOB_COMPARE: show_world(json); break;
    }
    if (json) ui.engine.string_free(json);
    free(note);
}

/* ---------- what each button does ---------- */

static void set_edit(Edit *e, const char *text) {
    snprintf(e->text, sizeof(e->text), "%s", text ? text : "");
    e->caret = strlen(e->text);
    ui.dirty = 1;
}

static void analyse_again(void) {
    set(&ui.fingerprint, NULL);
    start_job(JOB_REPORT, ui.path, NULL, T("Analysing..."));
}

static void go_home(void) {
    if (ui.busy) return;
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
    set(&ui.question, question);
    set(&ui.body, body);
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
    add_place(is_folder ? "Folder" : "File", name, "", NULL);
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
        add_place("Folder", "..", "", NULL);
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
    const char *parts[] = {ui.path, ui.header, ui.summary};
    for (int i = 0; i < 3; i++) room += parts[i] ? strlen(parts[i]) + 2 : 0;
    const Report *r = &ui.report;
    for (size_t i = 0; i < r->row_count; i++) room += strlen(r->rows[i].text) + 64;
    char *all = malloc(room);
    if (!all) return;
    size_t at = 0;
    for (int i = 0; i < 3; i++)
        if (parts[i]) at += (size_t)snprintf(all + at, room - at, "%s\n", parts[i]);
    for (size_t i = 0; i < r->row_count && at < room; i++) at += (size_t)snprintf(all + at, room - at, "%s\n", r->rows[i].text);
    ui.system.copy(all);
    free(all);
}

static void apply_language(const char *code) {
    if (!ui.engine.set_language || !ui.engine.set_language(code)) return;
    snprintf(ui.language, sizeof(ui.language), "%s", code);
}

static void apply_theme(const char *theme) {
    snprintf(ui.theme, sizeof(ui.theme), "%s", strcmp(theme, "light") == 0 ? "light" : "dark");
    ui.c = strcmp(ui.theme, "light") == 0 ? day : night;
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
    case ASK_PACKAGE: browse(BROWSE_PACKAGE, T("Save the package")); break;
    case ASK_CLOSE: ui.closing = 2; break;
    case ASK_LANGUAGE:
        if (!value) break;
        apply_language(value);
        save_text("language", value);
        if (ui.path) analyse_again();
        else go_home();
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

static int has_button(int b) {
    int report = ui.has_report && !ui.home;
    if (ui.browsing) return b == B_USE ? ui.browsing != BROWSE_FILE : b == B_BACK;
    if (b == B_USE || b == B_BACK || !ui.ready) return 0;
    if (b == B_ACCESS) return ui.home && ui.locked && !ui.busy;
    if (b == B_CANCEL) return ui.busy && can_stop(ui.running);
    if (ui.busy) return 0;
    switch (b) {
    case B_PREVIEW: return report && ui.path && !ui.inspecting && !ui.fingerprint && !ui.report.nothing && ui.verdict == VERDICT_BAD;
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
    case B_ANALYSE: return T("Analyse");
    case B_GROUP: return ui.by_cause ? T("Show all findings") : T("Group by cause");
    case B_THEME: return strcmp(ui.theme, "light") == 0 ? T("Light") : T("Dark");
    case B_PREVIEW: return T("Preview repair");
    case B_APPLY: return T("Apply repair...");
    case B_UNDO: return T("Undo repair...");
    case B_SHOW: return T("Show folder");
    case B_COPY: return T("Copy report");
    case B_PACKAGE: return T("Package...");
    case B_WORLD: return T("Inspect world");
    case B_CONVERT: return T("Convert");
    case B_COMPARE: return T("Compare...");
    case B_BUILD: return T("Build...");
    case B_CANCEL: return T("Cancel");
    case B_USE: return T("Use this folder");
    case B_BACK: return T("Back");
    case B_ACCESS: return T("Allow access");
    default: return "";
    }
}

static Icon button_icon(int b) {
    static const Icon icons[BUTTONS] = {ICON_HOME, ICON_FOLDER, ICON_FILE,  ICON_GLOBE, ICON_SUN,     ICON_PLAY,   ICON_LIST,  ICON_EYE,   ICON_WRENCH, ICON_UNDO,
                                        ICON_FOLDER, ICON_COPY, ICON_BOX,   ICON_GLOBE, ICON_SWAP,    ICON_COLUMNS, ICON_HAMMER, ICON_CROSS, ICON_CHECK,  ICON_BACK, ICON_CHECK};
    return icons[b];
}

static void press(int b) {
    ui.dirty = 1;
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
        apply_theme(strcmp(ui.theme, "light") == 0 ? "dark" : "light");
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
    case B_FOLDER: browse(BROWSE_FOLDER, T("Choose a pack, a world or a mods folder")); break;
    case B_FILE: browse(BROWSE_FILE, T("Choose a mod or a pack")); break;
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
            browse(BROWSE_PACKAGE, T("Save the package"));
        }
        break;
    case B_WORLD: start_job(JOB_WORLD, ui.path, NULL, T("Reading the world...")); break;
    case B_CONVERT: convert_it(1); break;
    case B_COMPARE: browse(BROWSE_BEFORE, T("Choose the version from before")); break;
    case B_BUILD: build_now(1); break;
    case B_USE: use_folder(ui.folder); break;
    case B_BACK: leave_browsing(); break;
    case B_ACCESS: ui.system.access(1); break;
    default: break;
    }
}

/* ---------- the list, chosen from ---------- */

static int px(int design) { return (int)((float)design * ui.scale + 0.5f); }
static int row_height(void) { return px(ui.narrow ? 58 : ui.system.touch ? 44 : 30); }
/* Anything a finger has to find is larger. */
static int tall_of(int design) { return px(ui.system.touch && design < 44 ? 44 : design); }
static long rows_shown(void) {
    long n = ui.rows.h / row_height();
    return n > 0 ? n : 1;
}

static void clamp_top(void) {
    long all = (long)ui.view_count * row_height(), at = ui.top * row_height() + ui.slide, highest = all - ui.rows.h;
    if (!ui.slide) highest = ((long)ui.view_count - rows_shown()) * row_height(); /* row by row, as a wheel goes */
    if (at >= highest) at = highest, ui.finger.speed = ui.finger.detail ? ui.finger.speed : 0;
    if (at < 0) at = 0;
    ui.top = at / row_height();
    ui.slide = (int)(at % row_height());
}

static void choose_row(long row) {
    if (!ui.view_count) return;
    if (row < 0) row = 0;
    if (row >= (long)ui.view_count) row = (long)ui.view_count - 1;
    ui.chosen = row;
    if (row <= ui.top) ui.top = row, ui.slide = 0;
    if (row >= ui.top + rows_shown()) ui.top = row - rows_shown() + 1, ui.slide = 0;
    size_t i = ui.view[row];
    if (ui.browsing) {
        set_detail(NULL);
    } else if (ui.home) {
        set_detail(ui.places[i].path);
    } else {
        const char *a = row_text(i), *b = "", *c = "";
        if (ui.inspecting) {
            b = ui.places[i].path;
            c = ui.places[i].more ? ui.places[i].more : ui.details ? ui.details : "";
        } else if (use_causes()) {
            b = ui.causes[i].fix ? ui.causes[i].fix : "";
            c = ui.causes[i].places ? ui.causes[i].places : "";
        }
        size_t room = strlen(a) + strlen(b) + strlen(c) + 8;
        char *text = malloc(room);
        if (text) snprintf(text, room, ui.inspecting && *b ? "%s: %s\n%s" : *b ? "%s\n%s\n%s" : "%s%s\n%s", a, b, c);
        set_detail(text);
        free(text);
    }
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

static int button_width(int b) {
    if (!ui.narrow && ui.compact && b >= B_SHOW && b <= B_PACKAGE) return px(40);
    const char *label = button_label(b);
    return text_width(FACE_REGULAR, px(14), label, strlen(label)) + px(46);
}

static long lines_of(Canvas *c, Face face, int size, uint32_t color, Rect r, const char *text, long from);

/* How many lines a text takes in that width. */
static int line_count(Face face, int size, int wide, const char *text) { return (int)lines_of(NULL, face, size, 0, (Rect){0, 0, wide, 0}, text, 0); }

static void button(int b, Rect r) {
    ui.buttons[b] = r;
    ui.shown[b] = 1;
}

/* A phone: one column, what is open on top, and what it can do at the bottom. */
static void layout_narrow(void) {
    Rect a = ui.area;
    int m = px(12), gap = px(8), x = a.x + m, wide = a.w - m * 2, y = a.y, finger = px(44);
    int low = a.h < px(480); /* with the keyboard up, or lying on its side */
    button(B_THEME, (Rect){a.x + a.w - px(4) - finger, y + px(4), finger, finger});
    button(B_LANGUAGE, (Rect){a.x + a.w - px(4) - finger * 2, y + px(4), finger, finger});
    y += px(62);

    int nav = px(56), bottom = a.y + a.h;
    if (!low) {
        bottom -= nav;
        for (int i = B_HOME; i <= B_FILE; i++) button(i, (Rect){a.x + (i - B_HOME) * (a.w / 3), bottom, a.w / 3, nav});
    } else {
        for (int i = B_HOME; i <= B_FILE; i++) button(i, (Rect){a.x + a.w - px(4) - finger * (5 - i + B_HOME), a.y + px(4), finger, finger});
    }
    ui.path_rect = (Rect){0, 0, 0, 0};
    if (ui.home && !ui.locked && (!low || ui.focus == FOCUS_PATH)) {
        ui.path_rect = (Rect){x, y, wide - finger - gap, finger};
        button(B_ANALYSE, (Rect){x + wide - finger, y, finger, finger});
        y += finger + gap;
    }
    ui.hero = (Rect){x, y, wide, 0};
    if (!low) {
        int room = wide - px(66), head = line_count(FACE_BOLD, px(17), room, ui.header), body = line_count(FACE_REGULAR, px(13), room, ui.summary);
        head = head > 2 ? 2 : head < 1 ? 1 : head;
        body = body > 4 ? 4 : body;
        ui.hero.h = px(12) + head * (text_height(px(17)) + px(2)) + px(4) + body * (text_height(px(13)) + px(2)) + px(14);
        if (ui.hero.h < px(60)) ui.hero.h = px(60);
        y += ui.hero.h + gap;
    }
    for (int i = 0; i < TILES; i++) ui.tiles[i] = (Rect){0, 0, 0, 0};
    if (ui.tiles_known && !low && ui.view_count + ui.tile_counts[0] > 0) {
        int tile = (wide - px(6) * (TILES - 1)) / TILES;
        for (int i = 0; i < TILES; i++) ui.tiles[i] = (Rect){x + i * (tile + px(6)), y, tile, px(66)};
        y += px(66) + gap;
    }
    ui.filter_rect = (Rect){0, 0, 0, 0};
    if (ui.filter.text[0] || ui.focus == FOCUS_FILTER || row_total() > 8) {
        int count = px(66), group = 0;
        if (!place_rows() && ui.has_report && ui.cause_count) {
            group = finger + gap;
            button(B_GROUP, (Rect){x + wide - finger, y, finger, finger});
        }
        ui.filter_rect = (Rect){x, y, wide - count - group, finger};
        y += finger + gap;
    }
    /* the buttons, in as many rows as they need */
    int at = x, row = 0, order[BUTTONS], count = 0;
    for (int turn = 1; turn >= 0; turn--)
        for (int b = B_PREVIEW; b < BUTTONS; b++)
            if (has_button(b) && is_primary(b) == turn) order[count++] = b;
    ui.compact = 0;
    for (int i = 0; i < count; i++) {
        int w = button_width(order[i]);
        if (w > wide) w = wide;
        if (at > x && at + w > x + wide) at = x, row++;
        button(order[i], (Rect){at, row * (finger + gap), w, finger});
        at += w + gap;
    }
    int bar = count ? (row + 1) * (finger + gap) : 0;
    for (int i = 0; i < count; i++) ui.buttons[order[i]].y += bottom - bar;
    ui.bar = (Rect){x, bottom - bar, wide, bar};
    bottom -= bar;
    ui.detail_rect = (Rect){0, 0, 0, 0};
    if (ui.detail && *ui.detail && !ui.home && (!low || ui.focus == FOCUS_LIST)) {
        int lines = line_count(FACE_REGULAR, px(13), wide - px(28), ui.detail), most = (bottom - y) / 2;
        int high = lines * (text_height(px(13)) + px(2)) + px(18);
        if (high > most) high = most;
        ui.detail_rect = (Rect){x, bottom - gap - high, wide, high};
        bottom -= high + gap;
    }
    ui.list = (Rect){x, y, wide, bottom - gap - y};
    if (ui.list.h < 0) ui.list.h = 0;
    ui.rows = (Rect){x + 1, y + px(4), wide - 2, ui.list.h - px(8)};
    if (ui.rows.h < 0) ui.rows.h = 0;
}

static void layout(void) {
    memset(ui.shown, 0, sizeof(ui.shown));
    if (!ui.area_known) ui.area = (Rect){0, 0, ui.w, ui.h};
    ui.narrow = ui.area.w < px(700) || ui.area.h < px(560);
    if (ui.narrow) {
        layout_narrow();
        return;
    }
    Rect a = ui.area;
    int rail = px(212), m = px(16), gap = px(12), nav = tall_of(38);
    for (int i = B_HOME; i <= B_FILE; i++) {
        ui.buttons[i] = (Rect){a.x + px(10), a.y + px(92) + (i - B_HOME) * (nav + px(4)), rail - px(20), nav};
        ui.shown[i] = 1;
    }
    for (int i = B_LANGUAGE; i <= B_THEME; i++) {
        ui.buttons[i] = (Rect){a.x + px(10), a.y + a.h - m - nav * 2 - px(4) + (i - B_LANGUAGE) * (nav + px(4)), rail - px(20), nav};
        ui.shown[i] = 1;
    }
    int x = a.x + rail + m, wide = a.x + a.w - x - m, y = a.y + m;
    int analyse = button_width(B_ANALYSE);
    ui.path_rect = (Rect){x, y, wide - analyse - px(8), tall_of(40)};
    ui.buttons[B_ANALYSE] = (Rect){x + wide - analyse, y, analyse, tall_of(40)};
    ui.shown[B_ANALYSE] = 1;
    y += tall_of(40) + gap;
    ui.hero = (Rect){x, y, wide, px(104)};
    y += px(104) + gap;
    if (!ui.browsing) {
        int tile = (wide - px(10) * (TILES - 1)) / TILES;
        for (int i = 0; i < TILES; i++) ui.tiles[i] = (Rect){x + i * (tile + px(10)), y, tile, px(68)};
        y += px(68) + gap;
    }
    int count = px(60), group = 0;
    if (!place_rows() && ui.has_report && ui.cause_count) {
        group = button_width(B_GROUP) + px(8);
        ui.buttons[B_GROUP] = (Rect){x + wide - count - group + px(8), y, group - px(8), tall_of(34)};
        ui.shown[B_GROUP] = 1;
    }
    ui.filter_rect = (Rect){x, y, wide - count - group, tall_of(34)};
    y += tall_of(34) + px(8);
    int bar = tall_of(38), detail = px(104), list = a.y + a.h - y - gap - detail - gap - bar - m;
    if (list < px(90)) list = px(90);
    ui.list = (Rect){x, y, wide, list};
    ui.rows = (Rect){x + 1, y + px(28), wide - 2, list - px(32)};
    y += list + gap;
    ui.detail_rect = (Rect){x, y, wide, detail};
    y += detail + gap;

    ui.bar = (Rect){x, y, wide, bar};
    int needed = 0;
    ui.compact = 0;
    for (int b = B_PREVIEW; b < BUTTONS; b++)
        if (has_button(b)) needed += button_width(b) + px(8);
    ui.compact = needed > wide;
    int at = x;
    /* what comes next goes first */
    for (int turn = 1; turn >= 0; turn--) {
        for (int b = B_PREVIEW; b < BUTTONS; b++) {
            if (!has_button(b) || is_primary(b) != turn) continue;
            int w = button_width(b);
            ui.buttons[b] = (Rect){b == B_CANCEL ? x + wide - w : at, y, w, bar};
            ui.shown[b] = 1;
            at += w + px(8);
        }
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
            while (space > 0 && p[space] != ' ') space--;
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
    return ui.verdict == VERDICT_GOOD ? ui.c.good : ui.verdict == VERDICT_BAD ? ui.c.bad : ui.verdict == VERDICT_NOTHING ? ui.c.warn : ui.c.accent;
}

static void draw_button(Canvas *c, int b) {
    Rect r = ui.buttons[b];
    int nav = b <= B_THEME, hot = ui.hot == b && !ui.asking;
    if (nav && b == B_HOME && ui.narrow) fill_rect(c, (Rect){ui.area.x, r.y, r.w >= px(60) ? ui.area.w : 0, 1}, ui.c.line);
    int off = !ui.ready || (b == B_ANALYSE && (ui.busy || !ui.path_box.text[0])) || (nav && b != B_THEME && ui.busy);
    uint32_t ink = off ? between(nav ? ui.c.rail : ui.c.back, ui.c.dim, 0.55f) : ui.c.text, icon = off ? ink : ui.c.accent;
    if (!nav && is_primary(b) && b >= B_PREVIEW) {
        for (int i = 3; i >= 1; i--) fill_round(c, (Rect){r.x - i, r.y - i, r.w + i * 2, r.h + i * 2}, px(10), ui.c.accent, ui.c.accent, hot ? 30 : 16);
        fill_round(c, r, px(9), ui.c.primary_a, ui.c.primary_b, 255);
        ink = icon = ui.c.on_primary;
    } else if (nav) {
        int here = b == B_HOME && ui.home;
        if ((hot && !off) || here) {
            uint32_t tint = between(ui.c.rail, ui.c.accent, 0.13f);
            fill_round(c, r, px(8), tint, tint, 255);
        }
        if (here && !ui.narrow) fill_round(c, (Rect){r.x, r.y + r.h / 4, px(3), r.h / 2}, px(1), ui.c.accent, ui.c.accent, 255);
        if (!hot && !off) icon = ui.c.dim;
    } else {
        card(c, r, px(9), off ? ui.c.back : hot ? between(ui.c.card, ui.c.accent, 0.12f) : ui.c.card, hot && !off ? ui.c.accent : ui.c.line);
    }
    int size = px(16);
    if (ui.narrow && b <= B_FILE && r.w >= px(60)) { /* at the bottom, as phones have them */
        static const char *const labels[] = {"Home", "Folder", "File"};
        int wide = px(20);
        icon_draw(c, button_icon(b), r.x + (r.w - wide) / 2, r.y + px(9), wide, icon);
        line_middle(c, FACE_REGULAR, px(12), ink, (Rect){r.x + px(4), r.y + px(32), r.w - px(8), px(18)}, T(labels[b]));
        return;
    }
    if (ui.system.touch) size = px(18);
    if (r.w < px(60)) {
        icon_draw(c, button_icon(b), r.x + (r.w - size) / 2, r.y + (r.h - size) / 2, size, icon);
        return;
    }
    const char *label = button_label(b);
    char language[64] = "English";
    if (b == B_LANGUAGE && ui.engine.languages) {
        size_t n = strlen(ui.language);
        for (const char *line = ui.engine.languages(); *line;) {
            size_t whole = strcspn(line, "\n");
            if (strncmp(line, ui.language, n) == 0 && line[n] == '\t') snprintf(language, sizeof(language), "%.*s", (int)(whole - n - 1), line + n + 1);
            line += whole + (line[whole] ? 1 : 0);
        }
        label = language;
    }
    icon_draw(c, button_icon(b), r.x + px(13), r.y + (r.h - size) / 2, size, icon);
    line_in(c, FACE_REGULAR, px(14), ink, (Rect){r.x + px(37), r.y, r.w - px(40), r.h}, label);
}

static void draw_edit(Canvas *c, Rect r, const Edit *e, Icon icon, const char *hint, int focused, int enabled) {
    card(c, r, px(10), ui.c.field, focused ? ui.c.accent : ui.c.line);
    icon_draw(c, icon, r.x + px(11), r.y + (r.h - px(15)) / 2, px(15), ui.c.dim);
    Rect in = {r.x + px(38), r.y, r.w - px(48), r.h};
    int size = px(14);
    if (!e->text[0]) line_in(c, FACE_REGULAR, size, ui.c.dim, in, hint);
    /* the end of a long path is what tells it from others, and where the caret is */
    size_t from = 0;
    while (text_width(FACE_REGULAR, size, e->text + from, e->caret - from) > in.w - px(4)) {
        from++;
        while (((unsigned char)e->text[from] & 0xC0) == 0x80) from++;
    }
    line_in(c, FACE_REGULAR, size, enabled ? ui.c.text : ui.c.dim, in, e->text + from);
    if (focused) {
        int at = in.x + text_width(FACE_REGULAR, size, e->text + from, e->caret - from);
        fill_rect(c, (Rect){at, r.y + r.h / 2 - size / 2 - px(1), px(1) > 0 ? px(1) : 1, size + px(3)}, ui.c.accent);
    }
}

/* A row of a phone's list: what it says, and under it what it is. */
static void draw_row_narrow(Canvas *c, Rect r, size_t row, uint32_t tone, const char *label) {
    int small = px(12), tag = text_width(FACE_REGULAR, small, label, strlen(label)) + px(14), x = r.x + px(12), wide = r.w - px(16);
    if (tag > wide / 2) tag = wide / 2;
    line_in(c, FACE_REGULAR, px(15), ui.c.text, (Rect){x, r.y + px(6), wide, px(24)}, row_text(row));
    Rect t = {x, r.y + px(32), tag, px(19)};
    fill_round(c, t, px(5), tone, tone, 38);
    line_middle(c, FACE_REGULAR, small, tone, (Rect){t.x + px(5), t.y, t.w - px(10), t.h}, label);
    if (place_rows()) line_in(c, FACE_REGULAR, small, ui.c.dim, (Rect){x + tag + px(8), t.y, wide - tag - px(8), t.h}, ui.places[row].path);
    fill_rect(c, (Rect){x, r.y + r.h - 1, wide, 1}, between(ui.c.card, ui.c.line, 0.6f));
}

static void draw_list(Canvas *c) {
    if (ui.rows.h <= 0) return;
    card(c, ui.list, px(10), ui.c.card, ui.focus == FOCUS_LIST && !ui.home ? between(ui.c.line, ui.c.accent, 0.35f) : ui.c.line);
    int small = px(12), size = px(14), x = ui.list.x + px(12);
    int kind = px(ui.home ? 200 : ui.browsing ? 110 : 178), wide = ui.rows.w - px(14) - kind;
    int name = ui.home ? wide * 2 / 5 : ui.inspecting && ui.converted != 3 && wide > px(560) ? px(430) : ui.inspecting && ui.converted != 3 ? wide * 3 / 4 : wide;
    Rect head = {x, ui.list.y + px(4), kind, ui.narrow ? 0 : px(24)};
    if (!ui.narrow) line_in(c, FACE_REGULAR, small, ui.c.dim, head, T("Type"));
    head.x += kind;
    if (!ui.narrow) line_in(c, FACE_REGULAR, small, ui.c.dim, (Rect){head.x, head.y, name, head.h}, place_rows() ? T("Name") : T("Finding"));
    if (name < wide && !ui.narrow) line_in(c, FACE_REGULAR, small, ui.c.dim, (Rect){head.x + name, head.y, wide - name, head.h}, ui.inspecting ? T("Amount") : T("Folder"));
    clamp_top();
    Rect before = c->clip;
    c->clip = ui.rows;
    for (long i = ui.top; i < (long)ui.view_count && i < ui.top + rows_shown() + 2; i++) {
        size_t row = ui.view[i];
        Rect r = {ui.rows.x, ui.rows.y + (int)(i - ui.top) * row_height() - ui.slide, ui.rows.w - px(14), row_height()};
        if (i == ui.chosen) {
            uint32_t tint = between(ui.c.card, ui.c.accent, 0.17f);
            fill_round(c, (Rect){r.x + px(4), r.y + 1, r.w - px(4), r.h - 2}, px(6), tint, tint, 255);
            fill_round(c, (Rect){r.x + px(4), r.y + px(6), px(3), r.h - px(12)}, px(1), ui.c.accent, ui.c.accent, 255);
        }
        int tile = row_tile(row);
        uint32_t tone = ui.browsing ? ui.c.accent : tile ? tile_tone(tile) : strcmp(row_kind(row), "Recent") == 0 ? ui.c.accent : ui.c.warn;
        if (!place_rows() && strcmp(row_kind(row), "Change") == 0) tone = ui.c.accent;
        const char *label = T(row_kind(row));
        if (ui.narrow) {
            draw_row_narrow(c, r, row, tone, label);
            continue;
        }
        int tag = text_width(FACE_REGULAR, small, label, strlen(label)) + px(16);
        if (tag > kind - px(10)) tag = kind - px(10);
        Rect t = {x, r.y + (r.h - px(20)) / 2, tag, px(20)};
        fill_round(c, t, px(5), tone, tone, 38);
        line_middle(c, FACE_REGULAR, small, tone, (Rect){t.x + px(6), t.y, t.w - px(12), t.h}, label);
        line_in(c, FACE_REGULAR, size, ui.c.text, (Rect){x + kind, r.y, name - px(12), r.h}, row_text(row));
        if (name < wide) line_in(c, FACE_REGULAR, small, ui.c.dim, (Rect){x + kind + name, r.y, wide - name - px(8), r.h}, ui.places[row].path);
    }
    c->clip = before;
    if (!ui.view_count && !ui.busy && (ui.has_report || place_rows())) {
        const char *text = ui.filter.text[0] || ui.tile ? T("Nothing in the list matches the filter.") : ui.can_inspect || ui.targets ? T("Choose what to do with it below.") : T("No findings to list.");
        if (!ui.browsing) line_middle(c, FACE_REGULAR, size, ui.c.dim, (Rect){ui.rows.x, ui.rows.y + px(24), ui.rows.w, px(24)}, text);
    }
    if ((long)ui.view_count > rows_shown()) {
        Rect track = {ui.rows.x + ui.rows.w - px(9), ui.rows.y, px(5), ui.rows.h};
        int tall = (int)((long)track.h * rows_shown() / (long)ui.view_count);
        if (tall < px(24)) tall = px(24);
        long all = (long)ui.view_count * row_height() - ui.rows.h;
        int at = all > 0 ? (int)((long)(track.h - tall) * (ui.top * row_height() + ui.slide) / all) : 0;
        if (at > track.h - tall) at = track.h - tall;
        fill_round(c, (Rect){track.x, track.y + at, track.w, tall}, px(2), ui.c.dim, ui.c.dim, 150);
    }
}

static void draw_question(Canvas *c) {
    fill_round(c, (Rect){0, 0, ui.w, ui.h}, 0, ui.c.back, ui.c.back, 190);
    Rect a = ui.area;
    int step = tall_of(36), wide = px(560), m = px(ui.narrow ? 18 : 24), size = px(ui.narrow ? 15 : 14), tall = text_height(size) + px(2);
    if (wide > a.w - m * 2) wide = a.w - m * 2;
    Rect inner = {0, 0, wide - m * 2, 1 << 20};
    Rect nowhere = c->clip;
    c->clip = (Rect){0, 0, 0, 0};
    int body = ui.body ? (int)lines_in(c, size, 0, inner, ui.body, 0) * tall + px(10) : 0;
    int head = (int)lines_in(c, size, 0, inner, ui.question, 0) * tall;
    c->clip = nowhere;
    int most = (a.h - px(160)) / step, items = ui.item_count < most ? ui.item_count : most > 1 ? most : 1;
    int high = m + head + px(10) + body + items * step + (items ? px(10) : 0) + tall_of(38) + m;
    if (high > a.h && body) { /* the buttons have to be there, whatever it says */
        body -= high - a.h;
        if (body < tall) body = tall;
        high = m + head + px(10) + body + items * step + (items ? px(10) : 0) + tall_of(38) + m;
    }
    Rect r = {a.x + (a.w - wide) / 2, a.y + (a.h - high) / 2, wide, high};
    ui.ask_card = r;
    card(c, r, px(14), ui.c.card, ui.c.accent);
    int y = r.y + m;
    lines_in(c, size, ui.c.text, (Rect){r.x + m, y, inner.w, head}, ui.question, 0);
    y += head + px(10);
    if (ui.body) {
        lines_in(c, size, ui.c.dim, (Rect){r.x + m, y, inner.w, body}, ui.body, 0);
        y += body;
    }
    int first = ui.item >= items ? ui.item - items + 1 : 0;
    for (int i = 0; i < ui.item_count; i++) {
        ui.item_rects[i] = (Rect){0, 0, 0, 0};
        if (i < first || i >= first + items) continue;
        Rect row = {r.x + m, y, inner.w, step - px(2)};
        ui.item_rects[i] = row;
        if (i == ui.item) card(c, row, px(8), between(ui.c.card, ui.c.accent, 0.17f), ui.c.accent);
        line_in(c, FACE_REGULAR, size, ui.c.text, (Rect){row.x + px(12), row.y, row.w - px(24), row.h}, ui.items[i]);
        y += step;
    }
    if (items) y += px(10);
    const char *yes = ui.asking == ASK_TOLD ? T("OK") : ui.item_count ? T("Choose") : T("Yes"), *no = ui.item_count ? T("Cancel") : T("No");
    int yes_w = text_width(FACE_REGULAR, size, yes, strlen(yes)) + px(40), no_w = text_width(FACE_REGULAR, size, no, strlen(no)) + px(40);
    ui.yes = (Rect){r.x + wide - m - yes_w, y, yes_w, tall_of(38)};
    fill_round(c, ui.yes, px(9), ui.c.primary_a, ui.c.primary_b, 255);
    line_middle(c, FACE_REGULAR, size, ui.c.on_primary, ui.yes, yes);
    ui.no = (Rect){0, 0, 0, 0};
    if (ui.asking != ASK_TOLD) {
        ui.no = (Rect){ui.yes.x - px(8) - no_w, y, no_w, tall_of(38)};
        card(c, ui.no, px(9), ui.c.card, ui.c.line);
        line_middle(c, FACE_REGULAR, size, ui.c.text, ui.no, no);
    }
}

/* What is open, or what is going on, with its verdict. */
static void draw_hero(Canvas *c) {
    uint32_t tone = verdict_tone();
    card(c, ui.hero, px(12), ui.c.card, ui.c.line);
    fill_round(c, (Rect){ui.hero.x, ui.hero.y + px(12), px(4), ui.hero.h - px(24)}, px(2), tone, tone, 255);
    Rect badge = {ui.hero.x + px(12), ui.hero.y + px(14), px(32), px(32)};
    for (int i = 4; i >= 1; i--) fill_round(c, (Rect){badge.x - i * 2, badge.y - i * 2, badge.w + i * 4, badge.h + i * 4}, badge.w / 2 + i * 2, tone, tone, 14);
    fill_round(c, badge, badge.w / 2, tone, tone, 40);
    Icon sign = ui.browsing ? ICON_FOLDER : ui.verdict == VERDICT_GOOD ? ICON_CHECK : ui.verdict == VERDICT_NONE ? ICON_SEARCH : ICON_ALERT;
    icon_draw(c, sign, badge.x + px(7), badge.y + px(7), px(18), tone);
    uint32_t ink = ui.verdict == VERDICT_NONE ? ui.c.text : tone;
    Rect in = {ui.hero.x + px(54), ui.hero.y + px(10), ui.hero.w - px(66), ui.hero.h - px(20)};
    if (ui.narrow) {
        int tall = text_height(px(17)) + px(2), head = line_count(FACE_BOLD, px(17), in.w, ui.header);
        in.y += px(2);
        lines_of(c, FACE_BOLD, px(17), ink, (Rect){in.x, in.y, in.w, tall * 2}, ui.header, 0);
        in.y += (head > 2 ? 2 : head < 1 ? 1 : head) * tall + px(4);
        lines_in(c, px(13), ui.c.dim, (Rect){in.x, in.y, in.w, ui.hero.y + ui.hero.h - px(8) - in.y}, ui.summary, 0);
    } else {
        line_in(c, FACE_BOLD, px(21), ink, (Rect){in.x, in.y, in.w, px(34)}, ui.header);
        lines_in(c, px(13), ui.c.dim, (Rect){in.x, ui.hero.y + px(50), in.w, px(44)}, ui.summary, 0);
    }
    if (ui.busy) {
        Rect track = {ui.hero.x + px(12), ui.hero.y + ui.hero.h - px(6), ui.hero.w - px(24), px(3)};
        fill_round(c, track, px(1), ui.c.line, ui.c.line, 255);
        Rect done = track;
        if (ui.steps) {
            done.w = (int)((long)track.w * (long)(ui.step + 1) / (long)ui.steps);
        } else {
            done.w = track.w / 4;
            done.x += (ui.phase * px(12)) % (track.w - done.w + 1);
        }
        if (done.w > track.w) done.w = track.w;
        fill_round(c, done, px(1), ui.c.accent, ui.c.accent2, 255);
    }

}

void ui_draw(uint32_t *pixels, int w, int h) {
    ui.w = w;
    ui.h = h;
    layout();
    Canvas canvas = {pixels, w, h, {0, 0, w, h}}, *c = &canvas;
    int rail = px(212);
    fill_rect(c, (Rect){0, 0, w, h}, ui.c.back);
    int left = ui.area.x + rail;
    uint32_t dot = between(ui.c.back, ui.c.line, 0.6f);
    if (ui.narrow) left = 0;
    for (int y = px(11); y < h; y += px(22))
        for (int x = left + px(11); x < w; x += px(22)) fill_rect(c, (Rect){x, y, 1, 1}, dot);
    if (ui.narrow) {
        int foot = ui.area.y + ui.area.h - px(56);
        fill_rect(c, (Rect){0, 0, w, ui.area.y + px(52)}, ui.c.rail);
        fill_round(c, (Rect){0, ui.area.y + px(52), w, px(2)}, 0, ui.c.accent, ui.c.accent2, 255);
        if (ui.buttons[B_HOME].y == foot) fill_rect(c, (Rect){0, foot, w, h - foot}, ui.c.rail);
    } else {
        fill_rect(c, (Rect){0, 0, left - 1, h}, ui.c.rail);
        fill_rect(c, (Rect){left - 1, 0, 1, h}, ui.c.line);
        fill_round(c, (Rect){left, ui.area.y, w - left, px(2)}, 0, ui.c.accent, ui.c.accent2, 255);
    }

    /* the name, with its box */
    Rect mark = {ui.area.x + px(14), ui.area.y + px(18), px(46), px(46)};
    if (ui.narrow) mark = (Rect){ui.area.x + px(12), ui.area.y + px(9), px(34), px(34)};
    for (int i = 4; i >= 1; i--) fill_round(c, (Rect){mark.x - i * 2, mark.y - i * 2, mark.w + i * 4, mark.h + i * 4}, px(11) + i * 2, ui.c.accent, ui.c.accent, 9);
    if (sizeof(logo) == 96 * 96 * 4) picture_round(c, mark, px(11), logo, 96);
    if (ui.narrow) {
        int x = mark.x + mark.w + px(10), low = ui.hero.h == 0;
        /* with no room for the rest, what is open is said here */
        line_in(c, FACE_BOLD, px(low ? 15 : 19), low ? verdict_tone() : ui.c.text, (Rect){x, mark.y, ui.buttons[low ? B_HOME : B_LANGUAGE].x - x - px(6), mark.h}, low ? ui.header : "KEBITX");
    } else {
        line_in(c, FACE_BOLD, px(19), ui.c.text, (Rect){mark.x + px(56), mark.y, rail - px(76), px(24)}, "KEBITX");
        lines_in(c, px(11), ui.c.dim, (Rect){mark.x + px(56), mark.y + px(26), rail - px(78), px(34)}, T("Semantic engine for Minecraft packs"), 0);
    }

    if (ui.path_rect.h) draw_edit(c, ui.path_rect, &ui.path_box, ICON_FOLDER, T("Type or paste the path of a pack, a world, a mod or a mods folder"), ui.focus == FOCUS_PATH, 1);

    if (ui.hero.h) draw_hero(c);
    for (int i = 0; i < TILES && !ui.browsing; i++) {
        Rect r = ui.tiles[i];
        if (!r.h) continue;
        uint32_t ink = tile_tone(i);
        int active = ui.tile == i;
        card(c, r, px(10), ui.c.card, active ? ink : ui.c.line);
        if (active) fill_round(c, (Rect){r.x + px(12), r.y + r.h - px(4), r.w - px(24), px(2)}, px(1), ink, ink, 255);
        char number[32] = "\xE2\x80\x93";
        if (ui.tiles_known) snprintf(number, sizeof(number), "%zu", ui.tile_counts[i]);
        if (ui.narrow) {
            line_in(c, FACE_BOLD, px(18), ink, (Rect){r.x + px(8), r.y + px(2), r.w - px(10), px(26)}, number);
            lines_in(c, px(11), ui.c.dim, (Rect){r.x + px(8), r.y + px(27), r.w - px(10), px(36)}, tile_label(i), 0);
            continue;
        }
        line_in(c, FACE_BOLD, px(22), ui.tiles_known ? ink : ui.c.dim, (Rect){r.x + px(14), r.y + px(6), r.w - px(20), px(34)}, number);
        line_in(c, FACE_REGULAR, px(12), ui.c.dim, (Rect){r.x + px(14), r.y + px(41), r.w - px(20), px(20)}, tile_label(i));
    }

    if (ui.filter_rect.h)
        draw_edit(c, ui.filter_rect, &ui.filter, ICON_SEARCH, ui.narrow ? T("Filter the list") : T("Filter the list: a name, a file, a kind of problem (Ctrl+F)"), ui.focus == FOCUS_FILTER, 1);
    char count[64] = "";
    size_t total = row_total();
    if (total && ui.view_count != total) snprintf(count, sizeof(count), "%zu / %zu", ui.view_count, total);
    else if (total) snprintf(count, sizeof(count), "%zu", total);
    int count_w = text_width(FACE_REGULAR, px(12), count, strlen(count));
    if (ui.filter_rect.h && !(ui.narrow && ui.shown[B_GROUP]))
        line_in(c, FACE_REGULAR, px(12), ui.c.dim, (Rect){ui.hero.x + ui.hero.w - count_w, ui.filter_rect.y, count_w + 1, ui.filter_rect.h}, count);

    draw_list(c);
    if (ui.detail_rect.h) card(c, ui.detail_rect, px(10), ui.c.card, ui.c.line);
    Rect in = {ui.detail_rect.x + px(14), ui.detail_rect.y + px(9), ui.detail_rect.w - px(28), ui.detail_rect.h - px(16)};
    ui.detail_lines = ui.detail_rect.h ? lines_in(c, px(13), ui.c.text, in, ui.detail, ui.detail_top) : 0;
    for (int b = 0; b < BUTTONS; b++)
        if (ui.shown[b]) draw_button(c, b);
    if (ui.asking) draw_question(c);
    ui.dirty = 0;
}

/* ---------- what people do ---------- */

static int button_at(int x, int y) {
    for (int b = 0; b < BUTTONS; b++)
        if (ui.shown[b] && inside(ui.buttons[b], x, y)) return b;
    return -1;
}

void ui_mouse_move(int x, int y) {
    int hot = button_at(x, y);
    if (hot != ui.hot) {
        ui.hot = hot;
        ui.dirty = 1;
    }
}

void ui_mouse_down(int x, int y, uint32_t time) {
    ui.dirty = 1;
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
    int b = button_at(x, y);
    if (b >= 0) {
        press(b);
        return;
    }
    if (inside(ui.path_rect, x, y) || inside(ui.filter_rect, x, y)) {
        Edit *e = inside(ui.path_rect, x, y) ? &ui.path_box : &ui.filter;
        ui.focus = e == &ui.path_box ? FOCUS_PATH : FOCUS_FILTER;
        e->caret = strlen(e->text);
        keyboard(1);
        return;
    }
    keyboard(0);
    for (int i = 0; i < TILES; i++) {
        if (ui.browsing || !ui.tiles_known || !inside(ui.tiles[i], x, y)) continue;
        ui.tile = ui.tile == i ? 0 : i;
        rebuild_view();
        return;
    }
    if (!inside(ui.list, x, y)) return;
    ui.focus = FOCUS_LIST;
    if (!inside(ui.rows, x, y)) return;
    if (!ui.system.touch && x > ui.rows.x + ui.rows.w - px(14) && (long)ui.view_count > rows_shown()) {
        ui.top = (long)(y - ui.rows.y) * (long)ui.view_count / ui.rows.h - rows_shown() / 2;
        ui.slide = 0;
        clamp_top();
        return;
    }
    long row = ui.top + (y - ui.rows.y + ui.slide) / row_height();
    if (row >= (long)ui.view_count) return;
    int twice = ui.system.touch || (row == ui.last_row && time - ui.last_click < 450);
    ui.last_row = row;
    ui.last_click = time;
    choose_row(row);
    if (twice) {
        ui.last_row = -1;
        activate_row(row);
    }
}

void ui_wheel(int x, int y, int steps) {
    if (ui.asking) return;
    if (inside(ui.detail_rect, x, y)) {
        ui.detail_top += steps;
        long most = ui.detail_lines - ui.detail_rect.h / (text_height(px(13)) + px(2)) + 1;
        if (ui.detail_top > most) ui.detail_top = most;
        if (ui.detail_top < 0) ui.detail_top = 0;
    } else {
        ui.top += steps * 3;
        ui.slide = 0;
        clamp_top();
    }
    ui.dirty = 1;
}

/* Moves what is under the finger by pixels: the list, or the text below it. */
static void scroll_by(float pixels) {
    int tall = ui.finger.detail ? text_height(px(13)) + px(2) : 1;
    ui.finger.rest += pixels;
    int whole = (int)(ui.finger.rest / (float)tall);
    if (!whole) return;
    ui.finger.rest -= (float)(whole * tall);
    if (ui.finger.detail) {
        ui_wheel(ui.detail_rect.x, ui.detail_rect.y, whole);
    } else {
        long at = ui.top * row_height() + ui.slide + whole, most = (long)ui.view_count * row_height() - ui.rows.h;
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
        if (!ui.finger.dragging || ui.asking) return;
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
    int held = step == FINGER_UP && !ui.finger.dragging && time - ui.finger.time > 500 && (inside(ui.path_rect, x, y) || inside(ui.filter_rect, x, y));
    /* held still before it was lifted: it stays there */
    if (step == FINGER_LOST || time - ui.finger.time > 80 || !ui.finger.dragging) ui.finger.speed = 0;
    if (step == FINGER_UP && !ui.finger.dragging) ui_mouse_down(ui.finger.from_x, ui.finger.from_y, time);
    if (held && !ui.asking) ui.system.paste();
}

int ui_moving(void) { return !ui.finger.down && ui.finger.speed != 0; }

int ui_back(void) {
    ui.dirty = 1;
    if (ui.asking) {
        answer(0);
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
    if (ui.ready && ui.home && !ui.busy && ui.system.access && ui.locked == ui.system.access(0)) go_home();
    ui.dirty = 1;
}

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

void ui_text(const char *utf8, size_t bytes) {
    Edit *e = edit_in_focus();
    if (!e || ui.asking) return;
    char clean[4096];
    size_t n = 0;
    /* one line: what is pasted ends at its first */
    for (size_t i = 0; i < bytes && n + 1 < sizeof(clean) && utf8[i] != '\n' && utf8[i] != '\r'; i++)
        if ((unsigned char)utf8[i] >= 32 && utf8[i] != 127) clean[n++] = utf8[i];
    size_t have = strlen(e->text);
    if (!n || have + n >= sizeof(e->text)) return;
    memmove(e->text + e->caret + n, e->text + e->caret, have - e->caret + 1);
    memcpy(e->text + e->caret, clean, n);
    e->caret += n;
    if (e == &ui.filter) rebuild_view();
    ui.dirty = 1;
}

void ui_key(int key, char letter, int control, int shift) {
    ui.dirty = 1;
    if (ui.asking) {
        if (key == KEY_ESCAPE) answer(0);
        else if (key == KEY_ENTER) answer(1);
        else if (key == KEY_UP && ui.item > 0) ui.item--;
        else if (key == KEY_DOWN && ui.item + 1 < ui.item_count) ui.item++;
        return;
    }
    if (key == KEY_LETTER && control) {
        Edit *e = NULL;
        if (letter == 'o') press(shift ? B_FILE : B_FOLDER);
        else if (letter == 'l') e = &ui.path_box;
        else if (letter == 'f') e = &ui.filter;
        else if (letter == 'v') ui.system.paste();
        else if (letter == 'c' && ui.focus == FOCUS_LIST && ui.chosen >= 0 && (size_t)ui.chosen < ui.view_count)
            ui.system.copy(ui.home ? ui.places[ui.view[ui.chosen]].path : row_text(ui.view[ui.chosen]));
        if (e) {
            ui.focus = e == &ui.filter ? FOCUS_FILTER : FOCUS_PATH;
            e->caret = strlen(e->text);
        }
        return;
    }
    if (key == KEY_F5) {
        if (!ui.browsing) analyse_typed();
        return;
    }
    if (key == KEY_TAB) {
        ui.focus = ui.focus == FOCUS_LIST ? FOCUS_PATH : ui.focus == FOCUS_PATH ? FOCUS_FILTER : FOCUS_LIST;
        return;
    }
    Edit *e = edit_in_focus();
    if (key == KEY_ESCAPE) {
        if (e == &ui.filter && e->text[0]) {
            set_edit(e, "");
            rebuild_view();
        } else if (ui.browsing) {
            leave_browsing();
        } else if (ui.busy && can_stop(ui.running)) {
            press(B_CANCEL);
        }
        return;
    }
    if (e && key != KEY_UP && key != KEY_DOWN) {
        size_t from = e->caret, to = e->caret;
        switch (key) {
        case KEY_LEFT: e->caret = before(e, e->caret); return;
        case KEY_RIGHT: e->caret = after(e, e->caret); return;
        case KEY_HOME: e->caret = 0; return;
        case KEY_END: e->caret = strlen(e->text); return;
        case KEY_ENTER:
            if (e == &ui.path_box) {
                analyse_typed();
            } else if (ui.view_count) {
                ui.focus = FOCUS_LIST;
                choose_row(0);
            }
            return;
        case KEY_BACK: from = before(e, to); break;
        case KEY_DELETE: to = after(e, from); break;
        default: return;
        }
        memmove(e->text + from, e->text + to, strlen(e->text + to) + 1);
        e->caret = from;
        if (e == &ui.filter) rebuild_view();
        return;
    }
    switch (key) {
    case KEY_UP: choose_row(ui.chosen - 1); break;
    case KEY_DOWN: choose_row(ui.chosen + 1); break;
    case KEY_PAGE_UP: choose_row(ui.chosen - rows_shown()); break;
    case KEY_PAGE_DOWN: choose_row(ui.chosen + rows_shown()); break;
    case KEY_HOME: choose_row(0); break;
    case KEY_END: choose_row((long)ui.view_count - 1); break;
    case KEY_ENTER: activate_row(ui.chosen); break;
    case KEY_BACK:
        if (ui.browsing) browse_up();
        break;
    default: break;
    }
}

void ui_tick(void) {
    if (ui_moving()) {
        float speed = ui.finger.speed;
        scroll_by(speed * 16);
        /* it wears off */
        if (ui.finger.speed != 0) ui.finger.speed = speed * 0.95f;
        if (ui.finger.speed < 0.02f && ui.finger.speed > -0.02f) ui.finger.speed = 0;
        ui.dirty = 1;
    }
    if (!ui.busy) return;
    ui.phase++;
    ui.dirty = 1;
}

const char *ui_header(void) { return ui.header ? ui.header : ""; }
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
    ui.hot = -1;
    ui.chosen = ui.last_row = -1;
    ui.by_cause = 1;
    char theme[8] = "dark", code[8] = "";
    load_word("theme", theme, sizeof(theme));
    load_word("language", code, sizeof(code));
    apply_theme(theme);

    void *(*get)(const char *) = system->symbol;
    ui.engine.report = (ReportFn)get("kebitx_report_with_progress");
    ui.engine.world = (ReportFn)get("kebitx_world");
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
    ui.ready = ui.engine.report && ui.engine.world && ui.engine.plan && ui.engine.undo && ui.engine.convert_plan && ui.engine.apply && ui.engine.package && ui.engine.build &&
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
    else if (step == 'p') press(B_PREVIEW);
    else if (step == 'a' && ui.fingerprint) press(B_APPLY), answer(1);
    else if (step == 'u' && ui.backup) press(B_UNDO), answer(1);
    else if (step == 'w') press(B_WORLD);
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
