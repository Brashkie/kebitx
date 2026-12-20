/* See draw.h. A font is a file anyone could have put there: every number read from it is checked
 * against the size of the file before it is used as a place in it. */
#include "draw.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* ---------- colours and shapes ---------- */

/* Two colours at once: each has eight bits of room above it. */
static uint32_t mix(uint32_t under, uint32_t color, unsigned alpha) {
    if (alpha >= 255) return color;
    uint32_t rest = 255 - alpha;
    uint32_t odd = (under & 0xFF00FF) * rest + (color & 0xFF00FF) * alpha + 0x800080;
    uint32_t mid = ((under >> 8) & 0xFF) * rest + ((color >> 8) & 0xFF) * alpha + 0x80;
    odd = ((odd + ((odd >> 8) & 0xFF00FF)) >> 8) & 0xFF00FF; /* a division by 255, rounded */
    mid = (mid + (mid >> 8)) >> 8;
    return odd | (mid & 0xFF) << 8;
}

uint32_t between(uint32_t a, uint32_t b, float t) { return mix(a, b, (unsigned)(t * 255 + 0.5f)); }

static int least(int a, int b) { return a < b ? a : b; }
static int most(int a, int b) { return a > b ? a : b; }

/* What of a rectangle can be drawn on. */
static Rect visible(const Canvas *c, Rect r) {
    int x0 = most(most(r.x, c->clip.x), 0), y0 = most(most(r.y, c->clip.y), 0);
    int x1 = least(least(r.x + r.w, c->clip.x + c->clip.w), c->w), y1 = least(least(r.y + r.h, c->clip.y + c->clip.h), c->h);
    return (Rect){x0, y0, x1 > x0 ? x1 - x0 : 0, y1 > y0 ? y1 - y0 : 0};
}

static void blend(Canvas *c, int x, int y, uint32_t color, float cover, unsigned alpha) {
    if (cover <= 0) return;
    if (cover > 1) cover = 1;
    uint32_t *p = c->pixels + (size_t)y * (size_t)c->w + (size_t)x;
    *p = mix(*p, color, (unsigned)(cover * (float)alpha + 0.5f));
}

void fill_rect(Canvas *c, Rect r, uint32_t color) {
    Rect v = visible(c, r);
    for (int y = v.y; y < v.y + v.h; y++)
        for (int x = v.x; x < v.x + v.w; x++) c->pixels[(size_t)y * (size_t)c->w + (size_t)x] = color;
}

void fill_round(Canvas *c, Rect r, int radius, uint32_t from, uint32_t to, unsigned alpha) {
    if (r.w <= 0 || r.h <= 0) return;
    radius = least(radius, least(r.w, r.h) / 2);
    float hw = (float)r.w / 2, hh = (float)r.h / 2, rad = (float)radius;
    Rect v = visible(c, r);
    for (int y = v.y; y < v.y + v.h; y++) {
        uint32_t *row = c->pixels + (size_t)y * (size_t)c->w;
        float qy = fabsf((float)(y - r.y) + 0.5f - hh) - (hh - rad);
        /* only a corner is round: between them every pixel is whole */
        int round = qy > 0 ? radius : 0, left = most(v.x, r.x + round), right = least(v.x + v.w, r.x + r.w - round);
        for (int x = v.x; x < v.x + v.w; x++) {
            uint32_t color = from == to ? from : between(from, to, (float)(x - r.x) / (float)r.w);
            if (x >= left && x < right) {
                if (from == to && alpha >= 255) {
                    for (; x < right; x++) row[x] = color;
                    x--;
                } else {
                    row[x] = mix(row[x], color, alpha);
                }
                continue;
            }
            float qx = fabsf((float)(x - r.x) + 0.5f - hw) - (hw - rad);
            float cover = qx > 0 && qy > 0 ? 0.5f - (sqrtf(qx * qx + qy * qy) - rad) : 1;
            blend(c, x, y, color, cover, alpha);
        }
    }
}

void card(Canvas *c, Rect r, int radius, uint32_t fill, uint32_t line) {
    fill_round(c, r, radius, line, line, 255);
    fill_round(c, (Rect){r.x + 1, r.y + 1, r.w - 2, r.h - 2}, radius - 1, fill, fill, 255);
}

void picture_round(Canvas *c, Rect r, int radius, const unsigned char *bgra, int side) {
    float half = (float)r.w / 2, rad = (float)radius, step = (float)side / (float)r.w;
    Rect v = visible(c, r);
    for (int y = v.y; y < v.y + v.h; y++) {
        for (int x = v.x; x < v.x + v.w; x++) {
            float qx = fabsf((float)(x - r.x) + 0.5f - half) - (half - rad), qy = fabsf((float)(y - r.y) + 0.5f - half) - (half - rad);
            float cover = qx > 0 && qy > 0 ? 0.5f - (sqrtf(qx * qx + qy * qy) - rad) : 1;
            /* the mean of the pixels that fall on this one */
            int x0 = (int)((float)(x - r.x) * step), x1 = (int)((float)(x - r.x + 1) * step), y0 = (int)((float)(y - r.y) * step), y1 = (int)((float)(y - r.y + 1) * step);
            x1 = least(most(x1, x0 + 1), side);
            y1 = least(most(y1, y0 + 1), side);
            unsigned sum[3] = {0}, count = 0;
            for (int py = y0; py < y1; py++)
                for (int px = x0; px < x1; px++, count++)
                    for (int i = 0; i < 3; i++) sum[i] += bgra[((size_t)py * (size_t)side + (size_t)px) * 4 + (size_t)i];
            if (count) blend(c, x, y, (sum[2] / count) << 16 | (sum[1] / count) << 8 | sum[0] / count, cover, 255);
        }
    }
}

/* ---------- icons: strokes on a square of 16 ---------- */


static void stroke(Canvas *c, float x0, float y0, float x1, float y1, float width, uint32_t color) {
    float half = width / 2, dx = x1 - x0, dy = y1 - y0, length = dx * dx + dy * dy;
    Rect box = {(int)floorf(fminf(x0, x1) - half) - 1, (int)floorf(fminf(y0, y1) - half) - 1, 0, 0};
    box.w = (int)ceilf(fmaxf(x0, x1) + half) + 2 - box.x;
    box.h = (int)ceilf(fmaxf(y0, y1) + half) + 2 - box.y;
    Rect v = visible(c, box);
    for (int y = v.y; y < v.y + v.h; y++) {
        for (int x = v.x; x < v.x + v.w; x++) {
            float px = (float)x + 0.5f - x0, py = (float)y + 0.5f - y0;
            float t = length > 0 ? (px * dx + py * dy) / length : 0;
            t = t < 0 ? 0 : t > 1 ? 1 : t;
            float ex = px - t * dx, ey = py - t * dy;
            blend(c, x, y, color, half + 0.5f - sqrtf(ex * ex + ey * ey), 255);
        }
    }
}

void line_draw(Canvas *c, float x0, float y0, float x1, float y1, float width, uint32_t color) { stroke(c, x0, y0, x1, y1, width, color); }

static void ring(Canvas *c, float cx, float cy, float rx, float ry, float from, float to, float width, uint32_t color) {
    int steps = 28;
    float x0 = cx + rx * cosf(from), y0 = cy + ry * sinf(from);
    for (int i = 1; i <= steps; i++) {
        float a = from + (to - from) * (float)i / (float)steps;
        float x1 = cx + rx * cosf(a), y1 = cy + ry * sinf(a);
        stroke(c, x0, y0, x1, y1, width, color);
        x0 = x1;
        y0 = y1;
    }
}

void icon_draw(Canvas *c, Icon icon, int x, int y, int size, uint32_t color) {
    /* points in half units of a 16 by 16 square; 99 lifts the pen */
    static const signed char home[] = {3, 15, 16, 4, 29, 15, 99, 7, 13, 7, 28, 25, 28, 25, 13, 99, 13, 28, 13, 19, 19, 19, 19, 28, 99, 99};
    static const signed char folder[] = {3, 26, 3, 6, 12, 6, 15, 10, 29, 10, 29, 26, 3, 26, 99, 99};
    static const signed char file[] = {7, 3, 19, 3, 26, 10, 26, 29, 7, 29, 7, 3, 99, 19, 3, 19, 10, 26, 10, 99, 99};
    static const signed char play[] = {9, 5, 25, 16, 9, 27, 9, 5, 99, 99};
    static const signed char pause[] = {11, 7, 11, 25, 99, 21, 7, 21, 25, 99, 99};
    static const signed char undo[] = {12, 4, 5, 11, 12, 18, 99, 5, 11, 20, 11, 26, 16, 26, 21, 20, 27, 11, 27, 99, 99};
    static const signed char copy[] = {11, 3, 27, 3, 27, 21, 11, 21, 11, 3, 99, 11, 10, 5, 10, 5, 29, 21, 29, 21, 21, 99, 99};
    static const signed char box[] = {4, 10, 16, 4, 28, 10, 28, 23, 16, 29, 4, 23, 4, 10, 16, 16, 28, 10, 99, 16, 16, 16, 29, 99, 99};
    static const signed char cube[] = {16, 3, 28, 10, 28, 23, 16, 29, 4, 23, 4, 10, 16, 3, 99, 4, 10, 16, 16, 28, 10, 99, 16, 16, 16, 29, 99, 99};
    static const signed char image[] = {4, 6, 28, 6, 28, 26, 4, 26, 4, 6, 99, 5, 23, 12, 15, 18, 21, 22, 17, 27, 22, 99, 21, 11, 22, 11, 99, 99};
    static const signed char swap[] = {5, 11, 27, 11, 99, 22, 6, 27, 11, 22, 16, 99, 27, 21, 5, 21, 99, 10, 16, 5, 21, 10, 26, 99, 99};
    static const signed char columns[] = {5, 5, 13, 5, 13, 27, 5, 27, 5, 5, 99, 19, 5, 27, 5, 27, 27, 19, 27, 19, 5, 99, 99};
    static const signed char hammer[] = {4, 11, 11, 4, 20, 4, 24, 8, 17, 15, 11, 10, 4, 11, 99, 16, 13, 28, 27, 99, 99};
    static const signed char wrench[] = {5, 27, 17, 15, 99, 17, 15, 16, 9, 21, 4, 25, 5, 21, 9, 23, 11, 27, 7, 28, 11, 23, 16, 17, 15, 99, 99};
    static const signed char cross[] = {7, 7, 25, 25, 99, 25, 7, 7, 25, 99, 99};
    static const signed char check[] = {6, 17, 13, 24, 27, 9, 99, 99};
    static const signed char list[] = {5, 8, 6, 8, 99, 11, 8, 28, 8, 99, 5, 16, 6, 16, 99, 11, 16, 28, 16, 99, 5, 24, 6, 24, 99, 11, 24, 28, 24, 99, 99};
    static const signed char grid[] = {5, 5, 13, 5, 13, 13, 5, 13, 5, 5, 99, 19, 5, 27, 5, 27, 13, 19, 13, 19, 5, 99, 5, 19, 13, 19, 13, 27, 5, 27, 5, 19, 99, 19, 19, 27, 19, 27, 27, 19, 27, 19, 19, 99, 99};
    static const signed char back[] = {14, 7, 5, 16, 14, 25, 99, 5, 16, 28, 16, 99, 99};
    const signed char *path = icon == ICON_HOME      ? home
                              : icon == ICON_FOLDER  ? folder
                              : icon == ICON_FILE    ? file
                              : icon == ICON_PLAY    ? play
                              : icon == ICON_PAUSE   ? pause
                              : icon == ICON_UNDO    ? undo
                              : icon == ICON_COPY    ? copy
                              : icon == ICON_BOX     ? box
                              : icon == ICON_SWAP    ? swap
                              : icon == ICON_COLUMNS ? columns
                              : icon == ICON_HAMMER  ? hammer
                              : icon == ICON_WRENCH  ? wrench
                              : icon == ICON_CROSS   ? cross
                              : icon == ICON_CHECK   ? check
                              : icon == ICON_LIST    ? list
                              : icon == ICON_GRID    ? grid
                              : icon == ICON_BACK    ? back
                              : icon == ICON_CUBE    ? cube
                              : icon == ICON_IMAGE   ? image
                                                     : NULL;
    float unit = (float)size / 32, width = fmaxf(1.1f, (float)size / 13), ox = (float)x, oy = (float)y;
    for (int i = 0; path && path[i] != 99; i++) {
        for (; path[i + 2] != 99; i += 2)
            stroke(c, ox + path[i] * unit, oy + path[i + 1] * unit, ox + path[i + 2] * unit, oy + path[i + 3] * unit, width, color);
        i += 2;
    }
    const float turn = 6.2831853f;
    float cx = ox + 16 * unit, cy = oy + 16 * unit;
    switch (icon) {
    case ICON_GLOBE:
        ring(c, cx, cy, 12 * unit, 12 * unit, 0, turn, width, color);
        ring(c, cx, cy, 5 * unit, 12 * unit, 0, turn, width, color);
        stroke(c, cx - 12 * unit, cy, cx + 12 * unit, cy, width, color);
        break;
    case ICON_SUN:
        ring(c, cx, cy, 5 * unit, 5 * unit, 0, turn, width, color);
        for (int i = 0; i < 8; i++) {
            float a = turn * (float)i / 8;
            stroke(c, cx + 9 * unit * cosf(a), cy + 9 * unit * sinf(a), cx + 13 * unit * cosf(a), cy + 13 * unit * sinf(a), width, color);
        }
        break;
    case ICON_EYE:
        ring(c, cx, cy + 9 * unit, 14 * unit, 16 * unit, turn * 0.59f, turn * 0.91f, width, color);
        ring(c, cx, cy - 9 * unit, 14 * unit, 16 * unit, turn * 0.09f, turn * 0.41f, width, color);
        ring(c, cx, cy, 4 * unit, 4 * unit, 0, turn, width, color);
        break;
    case ICON_ALERT:
        ring(c, cx, cy, 12 * unit, 12 * unit, 0, turn, width, color);
        stroke(c, cx, cy - 6 * unit, cx, cy + unit, width, color);
        stroke(c, cx, cy + 6 * unit, cx, cy + 6.2f * unit, width * 1.2f, color);
        break;
    case ICON_INFO:
        ring(c, cx, cy, 12 * unit, 12 * unit, 0, turn, width, color);
        stroke(c, cx, cy - unit, cx, cy + 6 * unit, width, color);
        stroke(c, cx, cy - 6.2f * unit, cx, cy - 6 * unit, width * 1.2f, color);
        break;
    case ICON_PULSE: {
        static const float at[][2] = {{-13, 1}, {-7, 1}, {-3, -9}, {3, 9}, {7, 1}, {13, 1}};
        for (int i = 0; i < 5; i++) stroke(c, cx + at[i][0] * unit, cy + at[i][1] * unit, cx + at[i + 1][0] * unit, cy + at[i + 1][1] * unit, width, color);
        break;
    }
    case ICON_CLOCK:
        ring(c, cx, cy, 12 * unit, 12 * unit, 0, turn, width, color);
        stroke(c, cx, cy - 7 * unit, cx, cy, width, color);
        stroke(c, cx, cy, cx + 5 * unit, cy + 3 * unit, width, color);
        break;
    case ICON_SEARCH:
        ring(c, ox + 14 * unit, oy + 13 * unit, 8 * unit, 8 * unit, 0, turn, width, color);
        stroke(c, ox + 20 * unit, oy + 19 * unit, ox + 27 * unit, oy + 27 * unit, width, color);
        break;
    default: break;
    }
}

/* ---------- fonts ---------- */

typedef struct {
    const uint8_t *data;
    size_t size;
    size_t glyf, glyf_size, loca, loca_size, hmtx, hmtx_size, cmap; /* cmap: the table of characters in use */
    int cmap_format, long_loca;
    unsigned units, glyphs, metrics;
    int ascent, descent;
    size_t cff, cff_end, strings, global; /* a font of cubic curves: where its drawings and shared pieces are */
    size_t selector, parts, local;        /* which part of the font a glyph is of; each has its own pieces */
} Font;

#define FONTS_MOST 6
static Font fonts[FACES][FONTS_MOST];
static int font_count[FACES];

static unsigned u16at(const Font *f, size_t at) { return at + 2 <= f->size ? (unsigned)f->data[at] << 8 | f->data[at + 1] : 0; }
static int s16at(const Font *f, size_t at) { return (int16_t)u16at(f, at); }
static uint32_t u32at(const Font *f, size_t at) { return (uint32_t)u16at(f, at) << 16 | u16at(f, at + 2); }

static size_t table(const Font *f, size_t directory, const char *tag, size_t *size) {
    unsigned count = u16at(f, directory + 4);
    for (unsigned i = 0; i < count; i++) {
        size_t entry = directory + 12 + (size_t)i * 16;
        if (entry + 16 > f->size) break;
        if (memcmp(f->data + entry, tag, 4) != 0) continue;
        size_t at = u32at(f, entry + 8), length = u32at(f, entry + 12);
        if (at > f->size || length > f->size - at) return 0;
        if (size) *size = length;
        return at;
    }
    return 0;
}

/* ---------- CFF: the other way a font keeps its drawings ---------- */

/* An INDEX: how many things, and where each one is. */
static unsigned index_count(const Font *f, size_t at) { return u16at(f, at); }

static size_t offset_in(const Font *f, size_t at, unsigned i) {
    unsigned width = at + 2 < f->size ? f->data[at + 2] : 0;
    size_t p = at + 3 + (size_t)i * width, v = 0;
    if (width < 1 || width > 4 || p + width > f->size) return 0;
    for (unsigned k = 0; k < width; k++) v = v << 8 | f->data[p + k];
    return v;
}

/* The thing `i` of an INDEX, or 0 when there is none. */
static size_t index_get(const Font *f, size_t at, unsigned i, size_t *size) {
    unsigned count = index_count(f, at);
    if (!at || i >= count) return 0;
    size_t base = at + 2 + (size_t)(count + 1) * f->data[at + 2], from = offset_in(f, at, i), to = offset_in(f, at, i + 1);
    if (!from || to < from || base + to > f->cff_end - 1) return 0;
    *size = to - from;
    return base + from;
}

static size_t index_end(const Font *f, size_t at) {
    unsigned count = index_count(f, at);
    if (!count) return at + 2;
    return at + 2 + (size_t)(count + 1) * (at + 2 < f->size ? f->data[at + 2] : 0) + offset_in(f, at, count);
}

/* The numbers a DICT gives for an operator (1200 + n for those of two bytes); returns how many. */
static int dict_get(const Font *f, size_t at, size_t size, int wanted, long out[2]) {
    long stack[48];
    int n = 0;
    for (size_t p = at, end = at + size; p < end && end <= f->size;) {
        int b = f->data[p++];
        if (b <= 21) {
            int op = b == 12 && p < end ? 1200 + f->data[p++] : b;
            if (op == wanted) {
                for (int i = 0; i < 2; i++) out[i] = i < n ? stack[i] : 0;
                return n;
            }
            n = 0;
            continue;
        }
        long v = 0;
        if (b == 28) v = s16at(f, p), p += 2;
        else if (b == 29) v = (int32_t)u32at(f, p), p += 4;
        else if (b == 30) while (p < end && (f->data[p] & 15) != 15 && f->data[p] >> 4 != 15) p++;
        else if (b <= 246) v = b - 139;
        else if (b <= 250) v = (b - 247) * 256 + (p < end ? f->data[p] : 0) + 108, p++;
        else v = -(b - 251) * 256 - (p < end ? f->data[p] : 0) - 108, p++;
        if (b == 30) p++;
        if (n < 48) stack[n++] = v;
    }
    return 0;
}

/* Where the pieces of a part are, from the DICT that says where its private one is. */
static size_t local_pieces(const Font *f, size_t dict, size_t size) {
    long place[2], pieces[2];
    if (dict_get(f, dict, size, 18, place) != 2 || place[0] <= 0 || place[1] <= 0) return 0;
    size_t at = f->cff + (size_t)place[1];
    if (at > f->cff_end || (size_t)place[0] > f->cff_end - at) return 0;
    if (!dict_get(f, at, (size_t)place[0], 19, pieces) || pieces[0] <= 0 || (size_t)pieces[0] > f->cff_end - at) return 0;
    return at + (size_t)pieces[0];
}

static int cff_open(Font *f, size_t at, size_t size) {
    if (size < 8 || f->data[at] != 1) return -1;
    f->cff = at;
    f->cff_end = at + size;
    size_t names = at + f->data[at + 2], tops = index_end(f, names), length = 0;
    size_t top = index_get(f, tops, 0, &length);
    if (!top) return -1;
    f->global = index_end(f, index_end(f, tops));
    long v[2];
    if (!dict_get(f, top, length, 17, v) || v[0] <= 0 || (size_t)v[0] >= size) return -1;
    f->strings = at + (size_t)v[0];
    if (dict_get(f, top, length, 1237, v) && v[0] > 0 && (size_t)v[0] < size) f->selector = at + (size_t)v[0];
    if (dict_get(f, top, length, 1236, v) && v[0] > 0 && (size_t)v[0] < size) f->parts = at + (size_t)v[0];
    f->local = local_pieces(f, top, length);
    return f->global < f->cff_end ? 0 : -1;
}

static size_t pieces_of(const Font *f, unsigned glyph) {
    if (!f->selector || !f->parts) return f->local;
    unsigned part = 0;
    if (f->data[f->selector] == 0) {
        part = f->selector + 1 + glyph < f->size ? f->data[f->selector + 1 + glyph] : 0;
    } else if (f->data[f->selector] == 3) {
        unsigned ranges = u16at(f, f->selector + 1);
        for (unsigned i = 0; i < ranges; i++) {
            size_t range = f->selector + 3 + (size_t)i * 3;
            if (range + 5 > f->size || glyph < u16at(f, range)) break;
            part = f->data[range + 2];
        }
    }
    size_t size = 0, dict = index_get(f, f->parts, part, &size);
    return dict ? local_pieces(f, dict, size) : 0;
}

static int (*more_fonts)(void);
void font_on_missing(int (*more)(void)) { more_fonts = more; }

int font_add(Face face, const char *path) {
    if (font_count[face] >= FONTS_MOST) return -1;
    FILE *file = fopen(path, "rb");
    if (!file) return -1;
    uint8_t *data = NULL;
    size_t got = 0;
    if (fseek(file, 0, SEEK_END) == 0) {
        long size = ftell(file);
        rewind(file);
        /* the largest fonts there are have tens of megabytes */
        if (size > 12 && size < 128L << 20) data = malloc((size_t)size);
        if (data && fread(data, 1, (size_t)size, file) == (size_t)size) got = (size_t)size;
    }
    fclose(file);
    if (font_add_memory(face, data, got) == 0) return 0;
    free(data);
    return -1;
}

int font_add_memory(Face face, const void *data, size_t size) {
    if (!data || size <= 12 || font_count[face] >= FONTS_MOST) return -1;
    Font f = {.data = data, .size = size};
    size_t directory = f.size && memcmp(f.data, "ttcf", 4) == 0 ? u32at(&f, 12) : 0;
    size_t head = 0, hhea = 0, maxp = 0, cmap = 0, curves = 0, curves_size = 0;
    if (f.size) {
        head = table(&f, directory, "head", NULL);
        hhea = table(&f, directory, "hhea", NULL);
        maxp = table(&f, directory, "maxp", NULL);
        cmap = table(&f, directory, "cmap", NULL);
        f.glyf = table(&f, directory, "glyf", &f.glyf_size);
        f.loca = table(&f, directory, "loca", &f.loca_size);
        f.hmtx = table(&f, directory, "hmtx", &f.hmtx_size);
        curves = table(&f, directory, "CFF ", &curves_size);
    }
    if (curves && cff_open(&f, curves, curves_size) != 0) f.cff = 0;
    if (head && hhea && maxp && cmap && ((f.glyf && f.loca) || f.cff) && f.hmtx) {
        f.units = u16at(&f, head + 18);
        f.long_loca = s16at(&f, head + 50) != 0;
        f.ascent = s16at(&f, hhea + 4);
        f.descent = s16at(&f, hhea + 6);
        f.metrics = u16at(&f, hhea + 34);
        f.glyphs = u16at(&f, maxp + 4);
        unsigned tables = u16at(&f, cmap + 2);
        for (unsigned i = 0; i < tables; i++) {
            size_t at = cmap + u32at(&f, cmap + 4 + (size_t)i * 8 + 4);
            unsigned platform = u16at(&f, cmap + 4 + (size_t)i * 8);
            int format = (int)u16at(&f, at);
            /* the one with every character, over the one with the first 65536 */
            if ((platform == 0 || platform == 3) && (format == 12 || (format == 4 && f.cmap_format != 12))) {
                f.cmap = at;
                f.cmap_format = format;
            }
        }
    }
    if (!f.cmap || !f.units || !f.metrics || f.ascent <= 0) return -1;
    fonts[face][font_count[face]++] = f;
    return 0;
}

static unsigned glyph_of(const Font *f, uint32_t c) {
    if (f->cmap_format == 12) {
        uint32_t low = 0, high = u32at(f, f->cmap + 12);
        if (high > f->size / 12) return 0;
        while (low < high) {
            uint32_t mid = low + (high - low) / 2;
            size_t group = f->cmap + 16 + (size_t)mid * 12;
            if (c < u32at(f, group)) high = mid;
            else if (c > u32at(f, group + 4)) low = mid + 1;
            else return u32at(f, group + 8) + (c - u32at(f, group));
        }
        return 0;
    }
    if (c > 0xFFFF) return 0;
    unsigned segments = u16at(f, f->cmap + 6) / 2;
    size_t ends = f->cmap + 14, starts = ends + segments * 2 + 2, deltas = starts + segments * 2, offsets = deltas + segments * 2;
    for (unsigned i = 0; i < segments; i++) {
        if (c > u16at(f, ends + i * 2)) continue;
        unsigned start = u16at(f, starts + i * 2), offset = u16at(f, offsets + i * 2);
        if (c < start) return 0;
        if (!offset) return (c + u16at(f, deltas + i * 2)) & 0xFFFF;
        unsigned glyph = u16at(f, offsets + i * 2 + offset + (c - start) * 2);
        return glyph ? (glyph + u16at(f, deltas + i * 2)) & 0xFFFF : 0;
    }
    return 0;
}

/* ---------- outlines, to how much of each pixel they cover ---------- */

/* Each line adds, to the pixels it crosses, the area to its right; added up along a row, that is
 * the cover of each pixel. */
typedef struct {
    float *cover;
    int w, h;
    float scale, left, top; /* from the font's units to the picture */
} Raster;

static void raster_line(Raster *r, float x0, float y0, float x1, float y1) {
    if (y0 == y1) return;
    float way = y0 < y1 ? 1.0f : -1.0f;
    if (y0 > y1) {
        float t = x0;
        x0 = x1;
        x1 = t;
        t = y0;
        y0 = y1;
        y1 = t;
    }
    float slope = (x1 - x0) / (y1 - y0);
    if (y0 < 0) {
        x0 -= y0 * slope;
        y0 = 0;
    }
    float x = x0;
    for (int y = (int)y0; y < r->h && (float)y < y1; y++) {
        float top = fmaxf((float)y, y0), bottom = fminf((float)(y + 1), y1), dy = bottom - top;
        if (dy <= 0) continue;
        float next = x + slope * dy, d = way * dy;
        float a = fminf(x, next), b = fmaxf(x, next);
        x = next;
        a = fmaxf(0, fminf(a, (float)r->w - 1));
        b = fmaxf(0, fminf(b, (float)r->w - 1));
        float *row = r->cover + (size_t)y * (size_t)(r->w + 2);
        int first = (int)a, last = (int)ceilf(b);
        if (last <= first + 1) {
            float middle = (a + b) / 2 - (float)first;
            row[first] += d * (1 - middle);
            row[first + 1] += d * middle;
        } else {
            float step = 1 / (b - a), into = a - (float)first;
            float start = 0.5f * step * (1 - into) * (1 - into), out = b - (float)last + 1, end = 0.5f * step * out * out;
            row[first] += d * start;
            if (last == first + 2) {
                row[first + 1] += d * (1 - start - end);
            } else {
                float second = step * (1.5f - into);
                row[first + 1] += d * (second - start);
                for (int i = first + 2; i < last - 1; i++) row[i] += d * step;
                float before = second + (float)(last - first - 3) * step;
                row[last - 1] += d * (1 - before - end);
            }
            row[last] += d * end;
        }
    }
}

static void raster_curve(Raster *r, float x0, float y0, float cx, float cy, float x1, float y1) {
    float bend = fabsf(x0 - 2 * cx + x1) + fabsf(y0 - 2 * cy + y1);
    int steps = 1 + (int)sqrtf(bend * 2);
    if (steps > 24) steps = 24;
    float px = x0, py = y0;
    for (int i = 1; i <= steps; i++) {
        float t = (float)i / (float)steps, u = 1 - t;
        float x = u * u * x0 + 2 * u * t * cx + t * t * x1, y = u * u * y0 + 2 * u * t * cy + t * t * y1;
        raster_line(r, px, py, x, y);
        px = x;
        py = y;
    }
}

static size_t outline_of(const Font *f, unsigned glyph, size_t *size) {
    if (glyph >= f->glyphs) return 0;
    size_t width = f->long_loca ? 4 : 2, entry = (size_t)glyph * width;
    if (entry + width * 2 > f->loca_size) return 0;
    size_t from = f->long_loca ? u32at(f, f->loca + entry) : (size_t)u16at(f, f->loca + entry) * 2;
    size_t to = f->long_loca ? u32at(f, f->loca + entry + 4) : (size_t)u16at(f, f->loca + entry + 2) * 2;
    if (to <= from || to > f->glyf_size || to - from < 10) return 0;
    *size = to - from;
    return f->glyf + from;
}

#define POINTS_MOST 4096

/* A glyph's outline, moved and turned by m (xx, xy, yx, yy, dx, dy). */
static void raster_glyph(Raster *r, const Font *f, unsigned glyph, const float m[6], int depth) {
    size_t size = 0, at = outline_of(f, glyph, &size);
    if (!at || depth > 5) return;
    int contours = s16at(f, at);
    size_t p = at + 10, end = at + size;
    if (contours < 0) { /* made of other glyphs */
        for (int parts = 0; parts < 64; parts++) {
            unsigned flags = u16at(f, p), part = u16at(f, p + 2);
            p += 4;
            float n[6] = {1, 0, 0, 1, 0, 0};
            float dx, dy;
            if (flags & 1) {
                dx = (float)s16at(f, p);
                dy = (float)s16at(f, p + 2);
                p += 4;
            } else {
                dx = p < end ? (float)(int8_t)f->data[p] : 0;
                dy = p + 1 < end ? (float)(int8_t)f->data[p + 1] : 0;
                p += 2;
            }
            if (!(flags & 2)) dx = dy = 0; /* points to match, not a distance: none of the fonts in use does */
            if (flags & 8) {
                n[0] = n[3] = (float)s16at(f, p) / 16384;
                p += 2;
            } else if (flags & 0x40) {
                n[0] = (float)s16at(f, p) / 16384;
                n[3] = (float)s16at(f, p + 2) / 16384;
                p += 4;
            } else if (flags & 0x80) {
                for (int i = 0; i < 4; i++) n[i] = (float)s16at(f, p + (size_t)i * 2) / 16384;
                p += 8;
            }
            float whole[6] = {n[0] * m[0] + n[1] * m[2],        n[0] * m[1] + n[1] * m[3],        n[2] * m[0] + n[3] * m[2],
                              n[2] * m[1] + n[3] * m[3],        dx * m[0] + dy * m[2] + m[4],     dx * m[1] + dy * m[3] + m[5]};
            raster_glyph(r, f, part, whole, depth + 1);
            if (!(flags & 0x20) || p >= end) break;
        }
        return;
    }
    if (contours == 0 || p + (size_t)contours * 2 + 2 > end) return;
    int count = (int)u16at(f, p + (size_t)(contours - 1) * 2) + 1;
    if (count <= 0 || count > POINTS_MOST) return;
    size_t ends = p;
    p += (size_t)contours * 2;
    p += 2 + u16at(f, p);
    static uint8_t on[POINTS_MOST];
    static float xs[POINTS_MOST], ys[POINTS_MOST];
    static uint8_t flags[POINTS_MOST];
    for (int i = 0; i < count;) {
        if (p >= end) return;
        uint8_t flag = f->data[p++];
        int times = 1;
        if (flag & 8) {
            if (p >= end) return;
            times += f->data[p++];
        }
        for (; times-- && i < count; i++) flags[i] = flag;
    }
    for (int axis = 0; axis < 2; axis++) {
        int value = 0, small = axis ? 4 : 2, same = axis ? 0x20 : 0x10;
        for (int i = 0; i < count; i++) {
            if (flags[i] & small) {
                if (p >= end) return;
                value += flags[i] & same ? f->data[p] : -(int)f->data[p];
                p++;
            } else if (!(flags[i] & same)) {
                if (p + 2 > end) return;
                value += s16at(f, p);
                p += 2;
            }
            (axis ? ys : xs)[i] = (float)value;
        }
    }
    for (int i = 0; i < count; i++) {
        float x = xs[i] * m[0] + ys[i] * m[2] + m[4], y = xs[i] * m[1] + ys[i] * m[3] + m[5];
        xs[i] = x * r->scale - r->left;
        ys[i] = r->top - y * r->scale;
        on[i] = flags[i] & 1;
    }
    int from = 0;
    for (int k = 0; k < contours; k++) {
        int to = (int)u16at(f, ends + (size_t)k * 2);
        if (to >= count || to < from) return;
        int n = to - from + 1;
        /* between two points off the curve there is one on it, half way */
        float sx, sy;
        int first = 0;
        if (on[from]) {
            sx = xs[from];
            sy = ys[from];
            first = 1;
        } else if (on[to]) {
            sx = xs[to];
            sy = ys[to];
        } else {
            sx = (xs[from] + xs[to]) / 2;
            sy = (ys[from] + ys[to]) / 2;
        }
        float x = sx, y = sy, cx = 0, cy = 0;
        int bending = 0;
        for (int i = first; i < n; i++) {
            int q = from + i;
            if (on[q]) {
                if (bending) raster_curve(r, x, y, cx, cy, xs[q], ys[q]);
                else raster_line(r, x, y, xs[q], ys[q]);
                x = xs[q];
                y = ys[q];
                bending = 0;
            } else {
                if (bending) {
                    float mx = (cx + xs[q]) / 2, my = (cy + ys[q]) / 2;
                    raster_curve(r, x, y, cx, cy, mx, my);
                    x = mx;
                    y = my;
                }
                cx = xs[q];
                cy = ys[q];
                bending = 1;
            }
        }
        if (bending) raster_curve(r, x, y, cx, cy, sx, sy);
        else raster_line(r, x, y, sx, sy);
        from = to + 1;
    }
}

/* Draws a glyph of a CFF font; with no raster, only finds how much room it takes. */
typedef struct {
    Raster *raster;
    const Font *font;
    size_t local;
    float stack[48], x, y, start_x, start_y, box[4]; /* box: left, bottom, right, top */
    int n, hints, steps, open, ended, any;
} Pen;

static void pen_point(Pen *p, float x, float y) {
    if (!p->any) p->box[0] = p->box[2] = x, p->box[1] = p->box[3] = y;
    p->any = 1;
    p->box[0] = fminf(p->box[0], x);
    p->box[1] = fminf(p->box[1], y);
    p->box[2] = fmaxf(p->box[2], x);
    p->box[3] = fmaxf(p->box[3], y);
}

static void pen_segment(Pen *p, float x0, float y0, float x1, float y1) {
    const Raster *r = p->raster;
    if (r) raster_line(p->raster, x0 * r->scale - r->left, r->top - y0 * r->scale, x1 * r->scale - r->left, r->top - y1 * r->scale);
}

static void pen_line(Pen *p, float dx, float dy) {
    float x = p->x + dx, y = p->y + dy;
    pen_point(p, p->x, p->y);
    pen_point(p, x, y);
    pen_segment(p, p->x, p->y, x, y);
    p->x = x;
    p->y = y;
}

static void pen_curve(Pen *p, float ax, float ay, float bx, float by, float cx, float cy) {
    float x0 = p->x, y0 = p->y, x1 = x0 + ax, y1 = y0 + ay, x2 = x1 + bx, y2 = y1 + by, x3 = x2 + cx, y3 = y2 + cy;
    pen_point(p, x0, y0);
    pen_point(p, x1, y1); /* a curve stays within its four points */
    pen_point(p, x2, y2);
    pen_point(p, x3, y3);
    if (p->raster) {
        float bend = (fabsf(x0 - 2 * x1 + x2) + fabsf(y0 - 2 * y1 + y2) + fabsf(x1 - 2 * x2 + x3) + fabsf(y1 - 2 * y2 + y3)) * p->raster->scale;
        int steps = 1 + (int)sqrtf(bend * 3);
        if (steps > 24) steps = 24;
        float px = x0, py = y0;
        for (int i = 1; i <= steps; i++) {
            float t = (float)i / (float)steps, u = 1 - t, a = u * u * u, b = 3 * u * u * t, c = 3 * u * t * t, d = t * t * t;
            float x = a * x0 + b * x1 + c * x2 + d * x3, y = a * y0 + b * y1 + c * y2 + d * y3;
            pen_segment(p, px, py, x, y);
            px = x;
            py = y;
        }
    }
    p->x = x3;
    p->y = y3;
}

static void pen_move(Pen *p, float dx, float dy) {
    if (p->open) pen_segment(p, p->x, p->y, p->start_x, p->start_y);
    p->open = 1;
    p->start_x = p->x += dx;
    p->start_y = p->y += dy;
}

static void pen_run(Pen *p, size_t at, size_t size, int depth) {
    const Font *f = p->font;
    float *s = p->stack;
    for (size_t end = at + size; at < end && !p->ended;) {
        if (p->steps++ > 20000) p->ended = 1;
        int b = f->data[at++], n = p->n, i = 0;
        if (b >= 32 || b == 28) {
            float v;
            if (b == 28) v = (float)s16at(f, at), at += 2;
            else if (b <= 246) v = (float)(b - 139);
            else if (b <= 250) v = (float)((b - 247) * 256 + (at < end ? f->data[at] : 0) + 108), at++;
            else if (b <= 254) v = (float)(-(b - 251) * 256 - (at < end ? f->data[at] : 0) - 108), at++;
            else v = (float)(int32_t)u32at(f, at) / 65536, at += 4;
            if (p->n < 48) s[p->n++] = v;
            continue;
        }
        if (b == 10 || b == 29) {
            size_t pieces = b == 10 ? p->local : f->global, length = 0;
            unsigned count = pieces ? index_count(f, pieces) : 0;
            if (!n || depth > 9) return;
            long which = (long)s[--p->n] + (count < 1240 ? 107 : count < 33900 ? 1131 : 32768);
            size_t piece = which >= 0 && pieces ? index_get(f, pieces, (unsigned)which, &length) : 0;
            if (piece) pen_run(p, piece, length, depth + 1);
            continue;
        }
        if (b == 11) return;
        switch (b) {
        case 1: case 3: case 18: case 23: p->hints += n / 2; break;
        case 19: case 20:
            p->hints += n / 2;
            at += (size_t)(p->hints + 7) / 8;
            break;
        /* before the first of these there may be one number more, the width */
        case 21: if (n >= 2) pen_move(p, s[n - 2], s[n - 1]); break;
        case 22: if (n >= 1) pen_move(p, s[n - 1], 0); break;
        case 4: if (n >= 1) pen_move(p, 0, s[n - 1]); break;
        case 14:
            if (p->open) pen_segment(p, p->x, p->y, p->start_x, p->start_y);
            p->ended = 1;
            break;
        case 5: for (; i + 1 < n; i += 2) pen_line(p, s[i], s[i + 1]); break;
        case 6: case 7:
            for (int flat = b == 6; i < n; i++, flat = !flat) pen_line(p, flat ? s[i] : 0, flat ? 0 : s[i]);
            break;
        case 8: case 24:
            for (; i + 5 < n; i += 6) pen_curve(p, s[i], s[i + 1], s[i + 2], s[i + 3], s[i + 4], s[i + 5]);
            if (b == 24 && i + 1 < n) pen_line(p, s[i], s[i + 1]);
            break;
        case 25:
            for (; i + 7 < n; i += 2) pen_line(p, s[i], s[i + 1]);
            if (i + 5 < n) pen_curve(p, s[i], s[i + 1], s[i + 2], s[i + 3], s[i + 4], s[i + 5]);
            break;
        case 26: {
            float dx = n & 1 ? s[i++] : 0;
            for (; i + 3 < n; i += 4, dx = 0) pen_curve(p, dx, s[i], s[i + 1], s[i + 2], 0, s[i + 3]);
            break;
        }
        case 27: {
            float dy = n & 1 ? s[i++] : 0;
            for (; i + 3 < n; i += 4, dy = 0) pen_curve(p, s[i], dy, s[i + 1], s[i + 2], s[i + 3], 0);
            break;
        }
        case 30: case 31:
            for (int flat = b == 31; i + 3 < n; i += 4, flat = !flat) {
                float last = n - i == 5 ? s[i + 4] : 0;
                if (flat) pen_curve(p, s[i], 0, s[i + 1], s[i + 2], last, s[i + 3]);
                else pen_curve(p, 0, s[i], s[i + 1], s[i + 2], s[i + 3], last);
            }
            break;
        case 12: {
            int op = at < end ? f->data[at++] : 0;
            if (op == 34 && n >= 7) {
                pen_curve(p, s[0], 0, s[1], s[2], s[3], 0);
                pen_curve(p, s[4], 0, s[5], -s[2], s[6], 0);
            } else if (op == 35 && n >= 12) {
                pen_curve(p, s[0], s[1], s[2], s[3], s[4], s[5]);
                pen_curve(p, s[6], s[7], s[8], s[9], s[10], s[11]);
            } else if (op == 36 && n >= 9) {
                pen_curve(p, s[0], s[1], s[2], s[3], s[4], 0);
                pen_curve(p, s[5], 0, s[6], s[7], s[8], -(s[1] + s[3] + s[7]));
            } else if (op == 37 && n >= 11) {
                float dx = s[0] + s[2] + s[4] + s[6] + s[8], dy = s[1] + s[3] + s[5] + s[7] + s[9];
                int wide = fabsf(dx) > fabsf(dy);
                pen_curve(p, s[0], s[1], s[2], s[3], s[4], s[5]);
                pen_curve(p, s[6], s[7], s[8], s[9], wide ? s[10] : -dx, wide ? -dy : s[10]);
            }
            break;
        }
        default: break;
        }
        p->n = 0;
    }
}

static int pen_glyph(Raster *r, const Font *f, unsigned glyph, float box[4]) {
    size_t size = 0, at = index_get(f, f->strings, glyph, &size);
    if (!at) return 0;
    Pen p = {.raster = r, .font = f, .local = pieces_of(f, glyph)};
    pen_run(&p, at, size, 0);
    if (box) memcpy(box, p.box, sizeof(p.box));
    return p.any;
}

/* ---------- letters, each drawn once ---------- */

typedef struct {
    uint32_t key[2]; /* character; face and size */
    uint8_t *cover;
    int w, h, left, top;
    float advance;
} Letter;

#define LETTERS 4096
static Letter letters[LETTERS];

static float scale_of(const Font *f, int size) { return (float)size / (float)f->units; }

static const Letter *letter(Face face, int size, uint32_t c) {
    uint32_t other = (uint32_t)face << 16 | (uint32_t)size;
    uint32_t hash = (c * 2654435761u) ^ (other * 40503u);
    Letter *l = &letters[hash % LETTERS];
    if (l->advance > 0 && l->key[0] == c && l->key[1] == other) return l;
    free(l->cover);
    memset(l, 0, sizeof(*l));
    l->key[0] = c;
    l->key[1] = other;
    const Font *f = NULL;
    unsigned glyph = 0;
    for (int turn = 0; turn < 3 && !glyph; turn++) {
        if (turn == 2) {
            int (*more)(void) = more_fonts;
            more_fonts = NULL;
            if (!more || !more()) break;
        }
        Face from = turn ? FACE_REGULAR : face;
        for (int i = 0; i < font_count[from] && !glyph; i++) {
            f = &fonts[from][i];
            glyph = glyph_of(f, c);
        }
    }
    if (!glyph) f = font_count[face] ? &fonts[face][0] : font_count[FACE_REGULAR] ? &fonts[FACE_REGULAR][0] : NULL;
    l->advance = (float)size / 2;
    if (!f) return l;
    float scale = scale_of(f, size);
    unsigned metric = glyph < f->metrics ? glyph : f->metrics - 1;
    float advance = (float)u16at(f, f->hmtx + (size_t)metric * 4) * scale;
    if (advance > 0.1f) l->advance = advance;
    float box[4];
    if (f->cff) {
        if (!pen_glyph(NULL, f, glyph, box)) return l;
    } else {
        size_t length = 0, at = outline_of(f, glyph, &length);
        if (!at) return l;
        for (size_t i = 0; i < 4; i++) box[i] = (float)s16at(f, at + 2 + i * 2);
    }
    float x0 = box[0] * scale, y0 = box[1] * scale, x1 = box[2] * scale, y1 = box[3] * scale;
    if (!(fabsf(x0) < 8192 && fabsf(y0) < 8192 && fabsf(x1) < 8192 && fabsf(y1) < 8192)) return l;
    l->left = (int)floorf(x0) - 1;
    l->top = (int)ceilf(y1) + 1;
    l->w = (int)ceilf(x1) + 2 - l->left;
    l->h = l->top - (int)floorf(y0) + 1;
    if (l->w <= 0 || l->h <= 0 || l->w > size * 8 || l->h > size * 8) {
        l->w = l->h = 0;
        return l;
    }
    Raster r = {calloc((size_t)(l->w + 2) * (size_t)l->h, sizeof(float)), l->w, l->h, scale, (float)l->left, (float)l->top};
    l->cover = malloc((size_t)l->w * (size_t)l->h);
    if (r.cover && l->cover) {
        const float still[6] = {1, 0, 0, 1, 0, 0};
        if (f->cff) pen_glyph(&r, f, glyph, NULL);
        else raster_glyph(&r, f, glyph, still, 0);
        for (int y = 0; y < l->h; y++) {
            float sum = 0;
            for (int x = 0; x < l->w; x++) {
                sum += r.cover[(size_t)y * (size_t)(l->w + 2) + (size_t)x];
                float cover = fminf(fabsf(sum), 1);
                /* thin strokes on a screen read better a little heavier */
                l->cover[(size_t)y * (size_t)l->w + (size_t)x] = (uint8_t)(powf(cover, 0.82f) * 255 + 0.5f);
            }
        }
    } else {
        free(l->cover);
        l->cover = NULL;
        l->w = l->h = 0;
    }
    free(r.cover);
    return l;
}

/* The next character; what is not UTF-8 reads as a question mark, a byte at a time. */
static uint32_t next_char(const char **text, const char *end) {
    const uint8_t *p = (const uint8_t *)*text;
    uint32_t c = p[0];
    int more = c < 0x80 ? 0 : c >= 0xC2 && c < 0xE0 ? 1 : c >= 0xE0 && c < 0xF0 ? 2 : c >= 0xF0 && c < 0xF5 ? 3 : -1;
    if (more < 0 || (const char *)p + more >= end) {
        *text += 1;
        return more == 0 ? c : '?';
    }
    if (more) c &= 0x3Fu >> more;
    for (int i = 1; i <= more; i++) {
        if ((p[i] & 0xC0) != 0x80) {
            *text += 1;
            return '?';
        }
        c = c << 6 | (p[i] & 0x3Fu);
    }
    *text += more + 1;
    return c;
}

int text_ascent(int size) {
    const Font *f = &fonts[FACE_REGULAR][0];
    return font_count[FACE_REGULAR] ? (int)ceilf((float)f->ascent * scale_of(f, size)) : size;
}

int text_height(int size) {
    const Font *f = &fonts[FACE_REGULAR][0];
    return font_count[FACE_REGULAR] ? text_ascent(size) + (int)ceilf((float)-f->descent * scale_of(f, size)) : size * 5 / 4;
}

static float width_of(Face face, int size, const char *text, size_t bytes) {
    float w = 0;
    const char *p = text, *end = text + bytes;
    while (p < end && *p) {
        uint32_t c = next_char(&p, end);
        w += letter(face, size, c < 32 ? ' ' : c)->advance;
    }
    return w;
}

int text_width(Face face, int size, const char *text, size_t bytes) { return text ? (int)ceilf(width_of(face, size, text, bytes)) : 0; }

void text_draw(Canvas *c, Face face, int size, int x, int y, int room, uint32_t color, const char *text, size_t bytes) {
    if (!text || room <= 0) return;
    const char *p = text, *end = text + bytes;
    float pen = (float)x, limit = (float)(x + room);
    int cut = width_of(face, size, text, bytes) > (float)room;
    if (cut) limit -= letter(face, size, 0x2026)->advance;
    int baseline = y + text_ascent(size), ended = 0;
    while (!ended) {
        uint32_t ch;
        if (p >= end || !*p) break;
        ch = next_char(&p, end);
        const Letter *l = letter(face, size, ch < 32 ? ' ' : ch);
        if (cut && pen + l->advance > limit) {
            l = letter(face, size, 0x2026);
            ended = 1;
        }
        int left = (int)floorf(pen + 0.5f) + l->left, top = baseline - l->top;
        Rect v = visible(c, (Rect){left, top, l->w, l->h});
        for (int py = v.y; l->cover && py < v.y + v.h; py++) {
            for (int px = v.x; px < v.x + v.w; px++) {
                unsigned a = l->cover[(size_t)(py - top) * (size_t)l->w + (size_t)(px - left)];
                if (!a) continue;
                uint32_t *to = c->pixels + (size_t)py * (size_t)c->w + (size_t)px;
                *to = mix(*to, color, a);
            }
        }
        pen += l->advance;
    }
}
