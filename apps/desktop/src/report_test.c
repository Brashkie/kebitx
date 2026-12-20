/* The report reader, on what the engine writes and on what it must survive. */
#include <time.h>

#include "monitor.h"
#include "report.h"
#include "watch.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int failures;

#define CHECK(cond)                                                \
    do {                                                           \
        if (!(cond)) {                                             \
            fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #cond); \
            failures++;                                            \
        }                                                          \
    } while (0)

static void reads_a_report(void) {
    Report r;
    const char *json =
        "{ \"path\": \"C:\\\\mods\", \"engine\": \"2.5.0\", \"kind\": \"Fabric mod: a\","
        " \"extra\": {\"nested\": [1, true, null, \"]\"]}, \"broken\": 2,"
        " \"summary\": [\"Game: Java 26.3\", \"Classes: 7\"],"
        " \"notes\": [\"a note\"], \"problems\": [\"first\", \"second \\\"quoted\\\"\"] }";
    CHECK(report_parse(json, &r) == 0);
    CHECK(strcmp(r.path, "C:\\mods") == 0);
    CHECK(strcmp(r.kind, "Fabric mod: a") == 0);
    CHECK(r.broken == 2);
    CHECK(strcmp(r.summary, "Game: Java 26.3 | Classes: 7") == 0);
    CHECK(r.row_count == 3);
    /* problems come first, whatever the order of the keys */
    CHECK(r.rows[0].is_problem && strcmp(r.rows[0].text, "first") == 0);
    CHECK(r.rows[1].is_problem && strcmp(r.rows[1].text, "second \"quoted\"") == 0);
    CHECK(!r.rows[2].is_problem && strcmp(r.rows[2].text, "a note") == 0);
    report_free(&r);
}

static void reads_unicode(void) {
    Report r;
    /* cuerpo_ñ directly and as an escape, and an emoji as a surrogate pair */
    const char *json = "{\"kind\":\"cuerpo_\xC3\xB1 \\u00f1 \\ud83d\\ude00 \\ud83d!\"}";
    CHECK(report_parse(json, &r) == 0);
    CHECK(strcmp(r.kind, "cuerpo_\xC3\xB1 \xC3\xB1 \xF0\x9F\x98\x80 \xEF\xBF\xBD!") == 0);
    report_free(&r);
}

static void an_empty_report_is_a_report(void) {
    Report r;
    CHECK(report_parse("{\"kind\":\"x\",\"summary\":[],\"problems\":[],\"notes\":[]}", &r) == 0);
    CHECK(r.row_count == 0 && r.summary == NULL && r.broken == 0);
    report_free(&r);
}

static void reads_what_looks_wrong(void) {
    Report r;
    CHECK(report_parse("{\"kind\":\"k\",\"notes\":[\"n\"],\"dead\":[\"d\"],\"looks\":[\"l\"],\"problems\":[\"p\"],"
                       "\"note_causes\":[\"1\\tn\\t\\t\\t\"],\"look_causes\":[\"1\\tl\\tf\\tp\\tmodel|x\"],\"gallery\":true}",
                       &r) == 0);
    CHECK(r.row_count == 4 && r.cause_count == 2 && r.gallery);
    const char *order = "pldn";
    for (size_t i = 0; i < r.row_count && i < 4; i++) CHECK(r.rows[i].text[0] == order[i]);
    CHECK(r.rows[1].is_look && !r.rows[1].is_dead && !r.rows[1].is_problem);
    CHECK(r.causes[0].is_look && strcmp(r.causes[0].text, "1\tl\tf\tp\tmodel|x") == 0);
    CHECK(!r.causes[1].is_look && !r.causes[1].is_dead);
    report_free(&r);
}

static void reads_a_repair(void) {
    Report r;
    const char *preview =
        "{\"kind\":\"Repair preview\",\"broken\":1,\"summary\":[\"s\"],\"problems\":[\"Edit a\"],"
        "\"notes\":[],\"fingerprint\":\"abcd1234-1\"}";
    CHECK(report_parse(preview, &r) == 0);
    CHECK(strcmp(r.fingerprint, "abcd1234-1") == 0);
    CHECK(r.backup == NULL && !r.kept && !r.cancelled);
    CHECK(r.row_count == 1 && r.rows[0].is_problem);
    report_free(&r);

    CHECK(report_parse("{\"kind\":\"Repair kept\",\"kept\":true,\"backup\":\"C:\\\\b\"}", &r) == 0);
    CHECK(r.kept && strcmp(r.backup, "C:\\b") == 0);
    report_free(&r);

    CHECK(report_parse("{\"kind\":\"Repair rolled back\",\"kept\":false}", &r) == 0);
    CHECK(!r.kept && r.backup == NULL);
    report_free(&r);

    CHECK(report_parse("{\"kind\":\"Cancelled\",\"cancelled\":true}", &r) == 0);
    CHECK(r.cancelled);
    report_free(&r);

    CHECK(report_parse("{\"kind\":\"Nothing to analyse\",\"broken\":0,\"nothing\":true}", &r) == 0);
    CHECK(r.nothing && r.broken == 0);
    report_free(&r);

    CHECK(report_parse("{\"kind\":\"Bedrock pack\",\"broken\":0}", &r) == 0);
    CHECK(!r.nothing);
    report_free(&r);
}

/* A place: what, name and path, kept whole for the window to cut. */
static void reads_places(void) {
    Report r;
    CHECK(report_parse("{\"kind\":\"Places\",\"notes\":[\"World\\tMi mundo\\tC:\\\\w\"]}", &r) == 0);
    CHECK(r.row_count == 1 && strcmp(r.rows[0].text, "World\tMi mundo\tC:\\w") == 0);
    report_free(&r);

    /* what does nothing is neither a problem nor a plain note */
    CHECK(report_parse("{\"kind\":\"k\",\"dead\":[\"d\"],\"notes\":[\"n\"],\"problems\":[\"p\"]}", &r) == 0);
    CHECK(r.row_count == 3 && r.rows[0].is_problem && !r.rows[0].is_dead);
    CHECK(!r.rows[1].is_problem && r.rows[1].is_dead && strcmp(r.rows[1].text, "d") == 0);
    CHECK(!r.rows[2].is_problem && !r.rows[2].is_dead);
    report_free(&r);
}

static void reads_causes_and_packages(void) {
    Report r;
    const char *json =
        "{\"kind\":\"k\",\"package\":\"mcpack\",\"problem_causes\":[\"2\\tw\\tf\\ta\\nb\"],"
        "\"dead_causes\":[\"1\\tx\\ty\\tz\"],\"problems\":[\"a\",\"b\"]}";
    CHECK(report_parse(json, &r) == 0);
    report_free(&r);
    /* whichever key comes first, problems lead */
    const char *dead_first = "{\"kind\":\"k\",\"dead_causes\":[\"1\\tx\\ty\\tz\"],\"problem_causes\":[\"1\\tw\\tf\\ta\"]}";
    CHECK(report_parse(dead_first, &r) == 0);
    CHECK(r.cause_count == 2 && r.causes[0].is_problem && r.causes[1].is_dead);
    report_free(&r);
    CHECK(report_parse(json, &r) == 0);
    CHECK(strcmp(r.package, "mcpack") == 0 && r.package_file == NULL);
    CHECK(r.row_count == 2 && r.cause_count == 2);
    CHECK(r.causes[0].is_problem && !r.causes[0].is_dead && strcmp(r.causes[0].text, "2\tw\tf\ta\nb") == 0);
    CHECK(!r.causes[1].is_problem && r.causes[1].is_dead);
    report_free(&r);
    CHECK(report_parse("{\"kind\":\"k\",\"package_file\":\"C:\\\\a.mcpack\"}", &r) == 0);
    CHECK(strcmp(r.package_file, "C:\\a.mcpack") == 0);
    report_free(&r);
}

static void reads_a_world(void) {
    Report r;
    CHECK(report_parse("{\"kind\":\"k\",\"inspect\":true,\"nothing\":true}", &r) == 0);
    CHECK(r.inspect && r.nothing && !r.world_view);
    report_free(&r);
    CHECK(report_parse("{\"kind\":\"k\",\"world_view\":true,\"notes\":[\"Block\\tminecraft:stone\\t5\"]}", &r) == 0);
    CHECK(r.world_view && !r.inspect && r.row_count == 1 && r.details == NULL);
    report_free(&r);
    CHECK(report_parse("{\"kind\":\"k\",\"details\":\"a\nb\"}", &r) == 0);
    CHECK(strcmp(r.details, "a\nb") == 0);
    report_free(&r);
}

static void bad_text_is_an_error_never_a_crash(void) {
    const char *bad[] = {
        NULL,
        "",
        "null",
        "[]",
        "{",
        "{}", /* no kind */
        "{\"kind\"",
        "{\"kind\":",
        "{\"kind\":\"x",
        "{\"kind\":\"x\\",
        "{\"kind\":\"\\u12",
        "{\"kind\":3}",
        "{\"kind\":\"x\",\"problems\":[\"a\"",
        "{\"kind\":\"x\",\"problems\":[\"a\",",
        "{\"kind\":\"x\",\"problems\":3}",
        "{\"kind\":\"x\",\"summary\":[1]}",
        "{\"kind\":\"x\" \"broken\":1}",
    };
    for (size_t i = 0; i < sizeof(bad) / sizeof(bad[0]); i++) {
        Report r;
        CHECK(report_parse(bad[i], &r) == -1);
    }
    /* nesting far past the limit */
    size_t n = 200000;
    char *deep = malloc(n + 32);
    CHECK(deep != NULL);
    if (deep) {
        Report r;
        strcpy(deep, "{\"kind\":\"x\",\"a\":");
        size_t at = strlen(deep);
        memset(deep + at, '[', n);
        deep[at + n] = '\0';
        CHECK(report_parse(deep, &r) == -1);
        free(deep);
    }
    /* every prefix of a good report, at every cut */
    const char *good =
        "{\"kind\":\"k\",\"path\":\"p\\u00f1\",\"broken\":1,\"summary\":[\"s\"],"
        "\"problems\":[\"a\\n\"],\"notes\":[\"b\"],\"other\":{\"x\":[1,2]}}";
    size_t len = strlen(good);
    char *cut = malloc(len + 1);
    CHECK(cut != NULL);
    for (size_t i = 0; cut && i < len; i++) {
        Report r;
        memcpy(cut, good, i);
        cut[i] = '\0';
        CHECK(report_parse(cut, &r) == -1);
    }
    free(cut);
}

static const char *as_it_is(const char *text) { return text; }

/* Of this computer, as it is: this program is the one that asks, and it is there. */
static void the_computer_is_read(void) {
    Watch w;
    CHECK(watch_read(&w) == 1);
    CHECK(w.cores > 0);
    CHECK(w.memory > 0 && w.memory_used > 0 && w.memory_used <= w.memory);
    const WatchOne *own = &w.each[WATCH_KEBITX];
    CHECK(own->there && own->memory > 0 && own->memory < w.memory);
    CHECK(own->threads > 0);
    CHECK(own->open_for >= 0 && own->open_for < 3600);
    CHECK(own->cpu < 0); /* since when? it is the first */
    /* a while at work */
    volatile unsigned n = 0;
    for (clock_t from = clock(); clock() - from < CLOCKS_PER_SEC * 3 / 10;) n++;
    CHECK(watch_read(&w) == 1);
    CHECK(own->cpu > 0 && own->cpu <= 100);
    CHECK(w.cpu <= 100);
}

static void hours_are_kept_and_said(void) {
    MonitorLook look = {.scale = 1, .tr = as_it_is};
    char head[64], body[128], lines[WATCH_KINDS + 1][256];
    Watch w = {.cpu = 20, .cores = 4, .memory = 8ull << 30, .memory_used = 4ull << 30};
    CHECK(monitor_say(&look, head, sizeof(head), body, sizeof(body)) == MONITOR_WAITING);
    for (int i = 0; i < 4000; i++) monitor_add(&w, i);
    CHECK(monitor_say(&look, head, sizeof(head), body, sizeof(body)) == MONITOR_EASY);
    CHECK(strstr(body, "not open") != NULL);
    CHECK(monitor_lines(&look, lines) == 1);
    /* a moment at the top is not the limit; ten seconds are */
    w.cpu = 100;
    w.each[WATCH_JAVA] = (WatchOne){1, 75, -1, 3ull << 30, 0, 0, 3700, 80};
    monitor_add(&w, 4000);
    CHECK(monitor_say(&look, head, sizeof(head), body, sizeof(body)) == MONITOR_EASY);
    CHECK(strstr(body, "75 %") != NULL && strstr(body, "3.0 GB") != NULL);
    for (int i = 1; i < 10; i++) monitor_add(&w, 4000 + i);
    CHECK(monitor_say(&look, head, sizeof(head), body, sizeof(body)) == MONITOR_HIGH);
    w.memory_used = w.memory / 100 * 95;
    monitor_add(&w, 4010);
    CHECK(monitor_say(&look, head, sizeof(head), body, sizeof(body)) == MONITOR_FULL);
    CHECK(monitor_lines(&look, lines) == 2);
    CHECK(strcmp(lines[1], "Minecraft Java, Processor 75 %, Memory 3.0 GB, Most memory 3.0 GB, Disk 0 KB/s, Open for 1 h 01 min") == 0);
    /* every span, with the pointer on it, in windows of any size: nothing outside is touched */
    enum { W = 700, H = 500 };
    static uint32_t pixels[W * H];
    for (int span = 0; span < MONITOR_SPANS; span++) {
        CHECK(monitor_span(span) == span);
        for (int k = 0; k < 40; k++) {
            Canvas c = {pixels, W, H, {0, 0, W, H}};
            look.narrow = k & 1;
            look.mouse_x = k * 17;
            look.mouse_y = 80;
            monitor_draw(&c, (Rect){0, 0, k * 18, k * 13}, &look);
        }
    }
    /* nobody looked for a while: it starts again */
    monitor_add(&w, 9000);
    w.cpu = -1;
    monitor_add(&w, 9020);
    CHECK(monitor_say(&look, head, sizeof(head), body, sizeof(body)) == MONITOR_WAITING);
}

int main(void) {
    the_computer_is_read();
    hours_are_kept_and_said();
    reads_a_report();
    reads_unicode();
    an_empty_report_is_a_report();
    reads_a_repair();
    reads_what_looks_wrong();
    reads_places();
    reads_causes_and_packages();
    reads_a_world();
    bad_text_is_an_error_never_a_crash();
    if (failures) {
        fprintf(stderr, "%d check(s) failed\n", failures);
        return 1;
    }
    puts("report reader: all checks passed");
    return 0;
}
