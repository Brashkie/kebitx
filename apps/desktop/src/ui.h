/* The app's window for every system but Windows: what it shows, and what each click and key does,
 * drawn into memory. The system's own file (x11.c) puts the picture on the screen and passes on
 * what people do; headless.c does it with no screen, for tests on any system. */
#ifndef KEBITX_APP_UI_H
#define KEBITX_APP_UI_H

#include <stddef.h>
#include <stdint.h>

/* What the window asks of the system. */
typedef struct {
    /* a function of the engine, or NULL */
    void *(*symbol)(const char *name);
    /* runs `work` on a thread of its own; returns 0 if it started */
    int (*start)(void (*work)(void *), void *arg);
    /* from any thread: `ui_note(note)` is to be called on the window's */
    void (*post)(void *note);
    /* tells what is in a folder; returns -1 if it cannot be read */
    int (*list)(const char *folder, void (*each)(void *to, const char *name, int is_folder), void *to);
    /* opens a folder in the system's file manager */
    void (*show)(const char *folder);
    /* puts text on the clipboard; asks for what is there, which comes as `ui_text` */
    void (*copy)(const char *text);
    void (*paste)(void);
    const char *home;     /* where to start looking for folders */
    const char *settings; /* a folder for the settings, which may not exist yet; NULL: none are kept */
    int (*make_folder)(const char *folder);
    /* for phones; all of it may be left out */
    int touch;                  /* it is used with fingers: one tap opens */
    void (*keyboard)(int up);   /* shows the keyboard on the screen, or takes it away */
    int (*access)(int ask);     /* can files be read? With `ask`, the system is asked to let them */
} System;

enum { KEY_NONE, KEY_ENTER, KEY_ESCAPE, KEY_TAB, KEY_BACK, KEY_DELETE, KEY_LEFT, KEY_RIGHT, KEY_UP, KEY_DOWN, KEY_PAGE_UP, KEY_PAGE_DOWN, KEY_HOME, KEY_END, KEY_F5, KEY_LETTER };

typedef enum { FINGER_DOWN, FINGER_MOVE, FINGER_UP, FINGER_LOST } FingerStep;

/* Starts it; `language` is a code such as "es", used if none was chosen before. Returns -1 when the
 * engine is not there or is an older one: the window then says so. */
int ui_start(const System *system, const char *language, float scale);

/* Overrides what the settings say, for tests. */
void ui_force(const char *language, const char *theme);

/* Where nothing covers the window (a phone's bars, its keyboard); all of it unless told. */
void ui_area(int x, int y, int w, int h);

/* The screen it is on has other pixels: how large things are drawn from now on. */
void ui_scale(float scale);

/* The window is looked at again: what the system was asked for may have been given. */
void ui_awake(void);

/* Opens a pack, a world or a mod; NULL: the first screen. */
void ui_open(const char *path);

/* What it says on top; never NULL. */
const char *ui_header(void);

int ui_dirty(void);
int ui_busy(void);
/* The picture, of `w` by `h` pixels of 0xRRGGBB. */
void ui_draw(uint32_t *pixels, int w, int h);

/* Each returns whether the window has to be drawn again. `time` is in milliseconds. */
void ui_mouse_move(int x, int y);
void ui_mouse_down(int x, int y, uint32_t time);
void ui_wheel(int x, int y, int steps);
/* A finger: put down, moved, lifted. A tap is a click; what is dragged scrolls, and goes on a little. */
void ui_finger(int x, int y, uint32_t time, FingerStep step);
/* It is scrolling by itself: `ui_tick` is to be called about 60 times a second. */
int ui_moving(void);
/* A phone's way back: 0 when there is nowhere to go back to. */
int ui_back(void);
void ui_key(int key, char letter, int control, int shift);
void ui_text(const char *utf8, size_t bytes);
void ui_note(void *note);
/* While it is busy, a few times a second: what moves, moves. */
void ui_tick(void);

/* Someone closes the window: 1 if it can, 0 if it has to wait (and `ui_closing` then says when). */
int ui_close(void);
int ui_closing(void);

/* Tests: what a letter of `--steps` stands for, as on Windows. */
void ui_step(char step, const char *other);

#endif
