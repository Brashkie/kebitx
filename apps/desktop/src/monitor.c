/* See monitor.h. */
#include "monitor.h"

#include <stdio.h>
#include <string.h>

#define KEPT 3600 /* an hour, one a second */
#define SERIES (WATCH_KINDS + 1)
#define WHOLE WATCH_KINDS /* the whole computer, after the programs */

static struct {
    struct {
        double at;
        float cpu[SERIES], memory[SERIES]; /* of 100, and in bytes; less than 0: not there */
    } of[KEPT];
    int next, count, span, gpu;
    uint64_t most[WATCH_KINDS]; /* the most memory each has had */
    Watch now;
} m;

static const int spans[MONITOR_SPANS] = {120, 600, 3600};

int monitor_span(int choose) {
    if (choose >= 0 && choose < MONITOR_SPANS) m.span = choose;
    return m.span;
}

static int place(int back) { return (m.next - 1 - back + KEPT * 2) % KEPT; } /* the latest is 0 back */

void monitor_add(const Watch *w, double now) {
    if (m.count && (now - m.of[place(0)].at > 10 || now < m.of[place(0)].at)) {
        int span = m.span;
        memset(&m, 0, sizeof(m)); /* nobody was looking: what happened meanwhile is not known */
        m.span = span;
    }
    for (int i = 0; i < WATCH_KINDS; i++) {
        const WatchOne *one = &w->each[i];
        m.of[m.next].cpu[i] = one->there ? (float)one->cpu : -1;
        m.of[m.next].memory[i] = one->there ? (float)one->memory : -1;
        if (!one->there) m.most[i] = 0;
        else if (one->memory > m.most[i]) m.most[i] = one->memory;
        if (one->there && one->gpu >= 0) m.gpu = 1;
    }
    m.of[m.next].cpu[WHOLE] = (float)w->cpu;
    m.of[m.next].memory[WHOLE] = w->memory ? (float)w->memory_used : -1;
    m.of[m.next].at = now;
    m.next = (m.next + 1) % KEPT;
    if (m.count < KEPT) m.count++;
    m.now = *w;
}

/* ---------- words ---------- */

/* `text` with its {0} and {1}. */
static void fill(char *out, size_t room, const char *text, const char *a, const char *b) {
    size_t n = 0;
    for (const char *p = text; *p && n + 1 < room;) {
        if (p[0] == '{' && (p[1] == '0' || p[1] == '1') && p[2] == '}') {
            int k = snprintf(out + n, room - n, "%s", p[1] == '0' ? a : b);
            n += k < 0 ? 0 : (size_t)k < room - n ? (size_t)k : room - n - 1;
            p += 3;
        } else {
            out[n++] = *p++;
        }
    }
    out[n] = '\0';
}

static const char *percent(char out[32], double v) {
    if (v < 0) return "-";
    snprintf(out, 32, v > 0 && v < 9.95 ? "%.1f %%" : "%.0f %%", v);
    return out;
}

static const char *bytes(char out[32], double v) {
    if (v < 0) return "-";
    if (v < 1024 * 1024) snprintf(out, 32, "%.0f KB", v / 1024);
    else if (v < 1000.0 * 1024 * 1024) snprintf(out, 32, "%.0f MB", v / 1024 / 1024);
    else snprintf(out, 32, "%.1f GB", v / 1024 / 1024 / 1024);
    return out;
}

static const char *lasting(char out[32], double s) {
    long n = s > 0 ? (long)s : 0;
    if (n < 60) snprintf(out, 32, "%ld s", n);
    else if (n < 3600) snprintf(out, 32, "%ld min", n / 60);
    else snprintf(out, 32, "%ld h %02ld min", n / 3600, n / 60 % 60);
    return out;
}

static const char *disk(char out[32], const WatchOne *one) {
    char size[32];
    if (one->cpu < 0) return "-"; /* by the second, as the processor: not known yet */
    snprintf(out, 32, "%s/s", bytes(size, (double)(one->reads + one->writes)));
    return out;
}

/* The game that is open; of two, the one that works more. */
static const WatchOne *game(void) {
    const WatchOne *a = &m.now.each[WATCH_BEDROCK], *b = &m.now.each[WATCH_JAVA];
    return a->there && b->there ? (a->cpu >= b->cpu ? a : b) : a->there ? a : b->there ? b : NULL;
}

MonitorState monitor_say(const MonitorLook *look, char *head, size_t head_room, char *body, size_t body_room) {
    if (!m.count || (m.count < 2 && m.now.cpu < 0)) {
        snprintf(head, head_room, "%s", look->tr("Measuring..."));
        body[0] = '\0';
        return MONITOR_WAITING;
    }
    /* ten seconds: a moment at the top is nothing */
    double sum = 0;
    int known = 0;
    for (int i = 0; i < 10 && i < m.count; i++)
        if (m.of[place(i)].cpu[WHOLE] >= 0) sum += m.of[place(i)].cpu[WHOLE], known++;
    MonitorState state = m.now.memory && m.now.memory_used >= m.now.memory / 100 * 92 ? MONITOR_FULL : known && sum / known >= 90 ? MONITOR_HIGH : MONITOR_EASY;
    snprintf(head, head_room, "%s", look->tr(state == MONITOR_FULL ? "Memory is almost full" : state == MONITOR_HIGH ? "The processor is at its limit" : "There is room to spare"));
    const WatchOne *g = game();
    char a[32], b[32];
    if (look->only_self) snprintf(body, body_room, "%s", look->tr("On a phone, an app can only see what it uses itself."));
    else if (state == MONITOR_FULL) snprintf(body, body_room, "%s", look->tr("Close what you do not need: with no memory left, everything slows down."));
    else if (g && g->cpu >= 0) fill(body, body_room, look->tr("Minecraft uses {0} of the processor and {1} of memory."), percent(a, g->cpu), bytes(b, (double)g->memory));
    else if (g) body[0] = '\0';
    else snprintf(body, body_room, "%s", look->tr("Minecraft is not open. When you open it, what it uses appears here by itself."));
    return state;
}

static const char *name_of(int i, const MonitorLook *look) {
    return i == WHOLE ? look->tr("This computer") : i == WATCH_KEBITX ? "Kebitx" : i == WATCH_BEDROCK ? "Minecraft Bedrock" : "Minecraft Java";
}

/* The rows there are: the computer, the games that are open, and the app. */
static int rows(int out[SERIES]) {
    int n = 0;
    out[n++] = WHOLE;
    for (int i = WATCH_BEDROCK; i <= WATCH_JAVA; i++)
        if (m.now.each[i].there) out[n++] = i;
    if (m.now.each[WATCH_KEBITX].there) out[n++] = WATCH_KEBITX;
    return n;
}

/* What a row says in each column. */
enum { C_CPU, C_MEMORY, C_MOST, C_GPU, C_DISK, C_OPEN, COLUMNS };
static const char *const titles[COLUMNS] = {"Processor", "Memory", "Most memory", "Graphics", "Disk", "Open for"};
static void cell(char out[64], int row, int column, const MonitorLook *look) {
    char a[32], b[32];
    const char *text = "";
    if (row == WHOLE) {
        if (column == C_CPU) text = percent(a, m.now.cpu);
        if (column == C_MEMORY && m.now.memory) {
            fill(out, 64, look->tr("{0} of {1}"), bytes(a, (double)m.now.memory_used), bytes(b, (double)m.now.memory));
            return;
        }
    } else {
        const WatchOne *one = &m.now.each[row];
        switch (column) {
        case C_CPU: text = percent(a, one->cpu); break;
        case C_MEMORY: text = bytes(a, (double)one->memory); break;
        case C_MOST: text = bytes(a, (double)m.most[row]); break;
        case C_GPU: text = percent(a, one->gpu); break;
        case C_DISK: text = disk(a, one); break;
        default: text = lasting(a, one->open_for); break;
        }
    }
    snprintf(out, 64, "%s", text);
}

int monitor_lines(const MonitorLook *look, char lines[WATCH_KINDS + 1][256]) {
    int order[SERIES], n = m.count ? rows(order) : 0;
    for (int i = 0; i < n; i++) {
        int at = snprintf(lines[i], 256, "%s", name_of(order[i], look));
        for (int k = 0; k < COLUMNS; k++) {
            char text[64];
            cell(text, order[i], k, look);
            if (text[0] && (k != C_GPU || m.gpu) && at > 0 && at < 256) at += snprintf(lines[i] + at, 256 - (size_t)at, ", %s %s", look->tr(titles[k]), text);
        }
    }
    return n;
}

/* ---------- drawing ---------- */

static float scale;
static int px(int design) { return (int)((float)design * scale + 0.5f); }
static uint32_t tone(int series, const MonitorLook *look) { return series == WHOLE ? look->whole : look->each[series]; }

static void put(Canvas *c, Face face, int size, uint32_t color, int x, int y, int room, const char *text) { text_draw(c, face, size, x, y, room, color, text, strlen(text)); }
static int wide(Face face, int size, const char *text) { return text_width(face, size, text, strlen(text)); }
/* With its end at `x`. */
static void put_end(Canvas *c, Face face, int size, uint32_t color, int x, int y, const char *text) {
    int w = wide(face, size, text);
    put(c, face, size, color, x - w, y, w + 1, text);
}

static float value(int back, int series, int memory) { return memory ? m.of[place(back)].memory[series] : m.of[place(back)].cpu[series]; }

/* One of the two: `memory`, or the processor. */
static void chart(Canvas *c, Rect r, int memory, const MonitorLook *look) {
    char text[64], a[32];
    int pad = px(14), small = px(12), head = px(14), big = px(look->narrow ? 18 : 22), line = text_height(small);
    card(c, r, px(12), look->card, look->line);
    put(c, FACE_BOLD, head, look->text, r.x + pad, r.y + px(12), r.w / 2, look->tr(memory ? "Memory" : "Processor"));
    cell(text, WHOLE, memory ? C_MEMORY : C_CPU, look);
    put_end(c, FACE_BOLD, big, look->text, r.x + r.w - pad, r.y + px(9), text[0] ? text : "-");

    double top = memory ? (double)m.now.memory : 100, span = spans[m.span], now = m.of[place(0)].at;
    if (memory && !m.now.memory) return;
    int scale_w = wide(FACE_REGULAR, small, memory ? bytes(a, top) : "100 %") + px(8), foot = line + px(6);
    Rect p = {r.x + pad, r.y + px(12) + text_height(big) + px(8), r.w - pad * 2 - scale_w, 0};
    p.h = r.y + r.h - px(8) - foot - p.y;
    if (p.h < px(24) || p.w < px(60)) return;
    /* what each height is, and since when */
    for (int i = 0; i <= 2; i++) {
        int y = p.y + p.h * i / 2, label = y - line / 2;
        double v = top * (2 - i) / 2;
        fill_rect(c, (Rect){p.x, y, p.w, 1}, between(look->card, look->line, i == 2 ? 1 : 0.55f));
        put(c, FACE_REGULAR, small, look->dim, p.x + p.w + px(8), label, scale_w, i == 2 ? "0" : memory ? bytes(a, v) : percent(a, v));
    }
    put(c, FACE_REGULAR, small, look->dim, p.x, p.y + p.h + px(6), p.w / 2, m.span == 0 ? "-2 min" : m.span == 1 ? "-10 min" : "-1 h");
    put_end(c, FACE_REGULAR, small, look->dim, p.x + p.w, p.y + p.h + px(6), look->tr("now"));

    /* of those that fall on the same place, the highest: a peak is not lost for being short */
    float thick = 2 * scale;
    int step = px(2) > 0 ? px(2) : 1;
    static const int order[SERIES] = {WHOLE, WATCH_KEBITX, WATCH_JAVA, WATCH_BEDROCK};
    for (int o = 0; o < SERIES; o++) {
        int s = order[o], have = 0;
        float was_x = 0, was_y = 0;
        uint32_t color = tone(s, look);
        for (int back = 0; back < m.count;) {
            double ago = now - m.of[place(back)].at;
            if (ago > span) break;
            int column = (int)(ago / span * p.w) / step;
            float v = value(back, s, memory);
            for (back++; back < m.count && (int)((now - m.of[place(back)].at) / span * p.w) / step == column; back++)
                if (value(back, s, memory) > v) v = value(back, s, memory);
            if (v < 0) {
                have = 0;
                continue;
            }
            if (v > top) v = (float)top;
            float x = (float)(p.x + p.w) - (float)(ago / span * p.w), y = (float)p.y + (float)p.h * (1 - v / (float)top);
            if (have && s == WHOLE) /* the computer's is all there is under its line */
                for (int at = (int)x; at < (int)was_x; at++) {
                    float f = was_x > x ? ((float)at - x) / (was_x - x) : 0;
                    int from = (int)(y + (was_y - y) * f);
                    fill_rect(c, (Rect){at, from, 1, p.y + p.h - from}, between(look->card, color, 0.16f));
                }
            if (have) line_draw(c, x, y, was_x, was_y, thick, color);
            was_x = x, was_y = y, have = 1;
        }
    }

    /* under the pointer: what each was then */
    int mx = look->mouse_x, my = look->mouse_y;
    if (mx < p.x || mx > p.x + p.w || my < p.y || my > p.y + p.h) return;
    double ago = (double)(p.x + p.w - mx) / p.w * span;
    int at = -1;
    for (int back = 0; back < m.count; back++) {
        double here = now - m.of[place(back)].at;
        if (here > ago + span / p.w + 1) break;
        if (at < 0 || (here - ago) * (here - ago) < (now - m.of[place(at)].at - ago) * (now - m.of[place(at)].at - ago)) at = back;
    }
    if (at < 0) return;
    fill_rect(c, (Rect){mx, p.y, 1, p.h}, look->dim);
    char lines[SERIES][96], when[32];
    int keys[SERIES], n = 0, w = 0, tall = line + px(4);
    for (int o = 0; o < SERIES; o++) {
        int s = o == 0 ? WHOLE : o == 1 ? WATCH_BEDROCK : o == 2 ? WATCH_JAVA : WATCH_KEBITX;
        float v = value(at, s, memory);
        if (v < 0) continue;
        snprintf(lines[n], sizeof(lines[n]), "%s  %s", memory ? bytes(a, v) : percent(a, v), name_of(s, look));
        int one = wide(FACE_REGULAR, small, lines[n]) + px(20);
        if (one > w) w = one;
        keys[n++] = s;
    }
    if (!n) return;
    long gone = (long)(now - m.of[place(at)].at + 0.5);
    if (gone) snprintf(when, sizeof(when), "-%ld:%02ld", gone / 60, gone % 60);
    else snprintf(when, sizeof(when), "%s", look->tr("now"));
    Rect tip = {mx + px(12), p.y + px(4), w + px(20), (n + 1) * tall + px(14)};
    if (tip.x + tip.w > r.x + r.w - px(4)) tip.x = mx - px(12) - tip.w;
    if (tip.x < r.x + px(4)) tip.x = r.x + px(4);
    card(c, tip, px(8), between(look->card, look->text, 0.07f), look->line);
    put(c, FACE_BOLD, small, look->dim, tip.x + px(10), tip.y + px(7), w, when);
    for (int i = 0; i < n; i++) {
        int y = tip.y + px(7) + (i + 1) * tall;
        fill_round(c, (Rect){tip.x + px(10), y + line / 2 - px(2), px(12), px(3)}, px(1), tone(keys[i], look), tone(keys[i], look), 255);
        put(c, FACE_REGULAR, small, look->text, tip.x + px(30), y, w, lines[i]);
    }
}

void monitor_draw(Canvas *c, Rect in, const MonitorLook *look) {
    scale = look->scale;
    if (!m.count) return;
    int order[SERIES], n = rows(order), gap = px(look->narrow ? 10 : 14);
    int head = look->narrow ? 0 : px(34), tall = px(look->narrow ? 52 : 46), table = head + n * tall + px(8), least = px(look->narrow ? 100 : 150);
    Rect t = {in.x, in.y + in.h - table, in.w, table}, g = {in.x, in.y, in.w, in.h - table - gap};
    if (look->narrow) {
        int one = (g.h - gap) / 2, most = px(230);
        if (one > most) one = most;
        if (one >= least) {
            chart(c, (Rect){g.x, g.y, g.w, one}, 0, look);
            chart(c, (Rect){g.x, g.y + one + gap, g.w, one}, 1, look);
            t.y = g.y + (one + gap) * 2;
        } else {
            t.y = in.y; /* no room for lines: the numbers say it */
        }
    } else if (g.h >= least) {
        int one = (g.w - gap) / 2;
        if (g.h > px(560)) g.h = px(560), t.y = g.y + g.h + gap;
        chart(c, (Rect){g.x, g.y, one, g.h}, 0, look);
        chart(c, (Rect){g.x + one + gap, g.y, g.w - one - gap, g.h}, 1, look);
    } else {
        t.y = in.y;
    }

    card(c, t, px(12), look->card, look->line);
    int pad = px(16), size = px(14), small = px(12), shown[COLUMNS], k_count = 0;
    for (int k = 0; k < COLUMNS; k++)
        if (look->narrow ? k <= C_MEMORY : k != C_GPU || m.gpu) shown[k_count++] = k;
    int names = look->narrow ? t.w * 42 / 100 : t.w * 26 / 100, each = (t.w - pad * 2 - names) / k_count;
    for (int k = 0; k < k_count && head; k++) put_end(c, FACE_REGULAR, small, look->dim, t.x + pad + names + each * (k + 1), t.y + px(12), look->tr(titles[shown[k]]));
    for (int i = 0; i < n; i++) {
        int y = t.y + head + i * tall, s = order[i], middle = y + (tall - text_height(size)) / 2;
        if (i || head) fill_rect(c, (Rect){t.x + 1, y, t.w - 2, 1}, between(look->card, look->line, 0.6f));
        fill_round(c, (Rect){t.x + pad, y + tall / 2 - px(2), px(16), px(4)}, px(2), tone(s, look), tone(s, look), 255);
        put(c, FACE_BOLD, size, look->text, t.x + pad + px(26), middle, names - px(30), name_of(s, look));
        for (int k = 0; k < k_count; k++) {
            char text[64];
            cell(text, s, shown[k], look);
            if (s == WHOLE && shown[k] == C_MEMORY && m.now.memory) bytes(text, (double)m.now.memory_used); /* of how much, its lines say */
            put_end(c, k == 0 ? FACE_BOLD : FACE_REGULAR, size, look->text, t.x + pad + names + each * (k + 1), middle, text);
        }
    }
}
