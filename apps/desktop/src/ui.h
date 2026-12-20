/* The app's window, the same on every system: what it shows, and what each click and key does,
 * drawn into memory. The system's own file (win32.c, x11.c, mac.c, android.c) puts the picture on the screen and passes on
 * what people do; headless.c does it with no screen, for tests on any system. */
#ifndef KEBITX_APP_UI_H
#define KEBITX_APP_UI_H

#include <stddef.h>
#include <stdint.h>

struct Watch;

typedef enum { PICK_FOLDER, PICK_FILE, PICK_SAVE } PickKind;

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
    /* for systems with more; all of it may be left out */
    int (*dark)(void); /* is the system's theme dark? Then following it is one more theme */
    /* the system's own dialog: 1 and the path in `out`, 0 if nobody chose, -1 if it cannot be shown.
     * `places` are two folders of the game, or NULL; a file to save has a name and an extension */
    int (*pick)(PickKind what, const char *title, const char *accept, const char *name, const char *extension, const char *const places[2], char *out, size_t room);
    int (*whole)(const char *path, char *out, size_t room); /* a path from the root; 0 if it could */
    int (*watch)(struct Watch *out); /* what the computer is doing, from a thread of its own: see watch.h */
} System;

enum { KEY_NONE, KEY_ENTER, KEY_ESCAPE, KEY_TAB, KEY_BACK, KEY_DELETE, KEY_LEFT, KEY_RIGHT, KEY_UP, KEY_DOWN, KEY_PAGE_UP, KEY_PAGE_DOWN, KEY_HOME, KEY_END, KEY_F5, KEY_LETTER, KEY_FRONT /* to the first screen */ };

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
/* What was pulled (a selection, the list's bar) is let go. */
void ui_mouse_up(int x, int y);
/* The mouse's other buttons: what is seen at that place is moved with it until `ui_mouse_up`; 0 if nothing is. */
int ui_grab(int x, int y);
/* Two fingers, their middle and how far apart they are: they move what is seen and bring it nearer. */
void ui_pinch(int x, int y, double wide, int first);
typedef enum { CURSOR_ARROW, CURSOR_HAND, CURSOR_TEXT, CURSOR_MOVE } UiCursor;
UiCursor ui_cursor(void);
void ui_wheel(int x, int y, int steps);
/* A finger: put down, moved, lifted. A tap is a click; what is dragged scrolls, and goes on a little. */
void ui_finger(int x, int y, uint32_t time, FingerStep step);
/* In how many milliseconds `ui_tick` is to be called, and then again; 0: nothing moves by itself. */
int ui_wait(void);
/* Are there small pictures still to be drawn? `ui_tick` draws some. */
int ui_loading(void);
/* A phone's way back: 0 when there is nowhere to go back to. */
int ui_back(void);
void ui_key(int key, char letter, int control, int shift);
void ui_text(const char *utf8, size_t bytes);
void ui_note(void *note);
/* What moves, moves: see `ui_wait`. */
void ui_tick(void);

/* What is on the window, in the order of reading, for screen readers. The texts are good until it
 * changes; using a part is clicking it. */
typedef enum { PART_TEXT, PART_BUTTON, PART_EDIT, PART_ROW, PART_CHOICE, PART_ANSWER } PartKind;
typedef struct {
    PartKind kind;
    int id, x, y, w, h;
    const char *name, *more; /* never NULL */
    int off, chosen, focused;
} UiPart;
int ui_parts(UiPart *out, int most);
void ui_part_use(PartKind kind, int id);

/* For the frame the system draws around it, and for its dialogs. */
uint32_t ui_edge_color(void);
int ui_is_dark(void);
const char *ui_tr(const char *english);

/* Someone closes the window: 1 if it can, 0 if it has to wait (and `ui_closing` then says when). */
int ui_close(void);
int ui_closing(void);

/* Tests: what a letter of `--steps` stands for, as on Windows. */
void ui_step(char step, const char *other);

#endif
