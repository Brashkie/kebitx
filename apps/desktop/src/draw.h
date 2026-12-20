/* Drawing into memory, with no system code: smooth shapes, icons made of strokes, and text from
 * the system's TrueType fonts, read here. Every window that is not Windows' own is drawn with it. */
#ifndef KEBITX_APP_DRAW_H
#define KEBITX_APP_DRAW_H

#include <stddef.h>
#include <stdint.h>

typedef struct {
    int x, y, w, h;
} Rect;

/* Pixels of 0xRRGGBB, top down. Nothing is drawn outside `clip`. */
typedef struct {
    uint32_t *pixels;
    int w, h;
    Rect clip;
} Canvas;

typedef enum { FACE_REGULAR, FACE_BOLD, FACES } Face;

/* Adds a font file to those of a face; the first that has a character draws it. Returns 0, or -1
 * when it is not a TrueType font with outlines. */
int font_add(Face face, const char *path);

/* The same from memory, which has to stay as it is: a file can be mapped instead of read. */
int font_add_memory(Face face, const void *data, size_t size);

/* Called once for a character no font has: if it adds more fonts and returns 1, it is looked for again. */
void font_on_missing(int (*more)(void));

/* How far down from the top of a line of text its letters stand, and how tall a line is. */
int text_ascent(int size);
int text_height(int size);

/* The width of at most `bytes` of UTF-8 text. */
int text_width(Face face, int size, const char *text, size_t bytes);

/* One line with its top at `y`, cut with an ellipsis past `room` pixels. */
void text_draw(Canvas *c, Face face, int size, int x, int y, int room, uint32_t color, const char *text, size_t bytes);

void fill_rect(Canvas *c, Rect r, uint32_t color);

/* A rectangle with round corners, from one colour to another across, as opaque as `alpha` (255). */
void fill_round(Canvas *c, Rect r, int radius, uint32_t from, uint32_t to, unsigned alpha);

/* The same with a line around it. */
void card(Canvas *c, Rect r, int radius, uint32_t fill, uint32_t line);

/* A square picture of `side` pixels, in bytes of blue, green, red and one more, with round corners. */
void picture_round(Canvas *c, Rect r, int radius, const unsigned char *bgra, int side);

uint32_t between(uint32_t a, uint32_t b, float t);

typedef enum {
    ICON_NONE,
    ICON_HOME,
    ICON_FOLDER,
    ICON_FILE,
    ICON_GLOBE,
    ICON_SUN,
    ICON_PLAY,
    ICON_PAUSE,
    ICON_EYE,
    ICON_WRENCH,
    ICON_UNDO,
    ICON_COPY,
    ICON_BOX,
    ICON_SWAP,
    ICON_COLUMNS,
    ICON_HAMMER,
    ICON_CROSS,
    ICON_CHECK,
    ICON_ALERT,
    ICON_SEARCH,
    ICON_LIST,
    ICON_GRID,
    ICON_BACK,
    ICON_CUBE,
    ICON_IMAGE,
    ICON_INFO,
    ICON_CLOCK,
    ICON_PULSE
} Icon;

/* A line with round ends, `width` pixels thick. */
void line_draw(Canvas *c, float x0, float y0, float x1, float y1, float width, uint32_t color);

/* An icon in the square of `size` pixels from `x`, `y`. */
void icon_draw(Canvas *c, Icon icon, int x, int y, int size, uint32_t color);

#endif
