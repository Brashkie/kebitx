/* What the processor and the memory were doing, kept for an hour and drawn: two lines of time, and
 * under them who uses what. It asks nothing of the system (see watch.h) nor of the window. */
#ifndef KEBITX_APP_MONITOR_H
#define KEBITX_APP_MONITOR_H

#include "draw.h"
#include "watch.h"

typedef enum { MONITOR_WAITING, MONITOR_EASY, MONITOR_HIGH, MONITOR_FULL } MonitorState;

typedef struct {
    float scale;
    int narrow;    /* a phone: one column */
    int only_self; /* the system shows nothing of other programs */
    uint32_t card, line, text, dim, whole, each[WATCH_KINDS];
    int mouse_x, mouse_y;
    const char *(*tr)(const char *);
} MonitorLook;

#define MONITOR_SPANS 3 /* two minutes, ten, an hour */

/* One more reading, at `now` in seconds. After a time with none it starts again. */
void monitor_add(const Watch *w, double now);
int monitor_span(int choose); /* less than 0: only tells which it is */

/* How it goes, in a few words that anybody understands. */
MonitorState monitor_say(const MonitorLook *look, char *head, size_t head_room, char *body, size_t body_room);

void monitor_draw(Canvas *c, Rect in, const MonitorLook *look);

/* What it shows, as text: a line for the computer and for each program. Returns how many lines. */
int monitor_lines(const MonitorLook *look, char lines[WATCH_KINDS + 1][256]);

#endif
