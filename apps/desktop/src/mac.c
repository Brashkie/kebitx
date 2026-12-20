/* kebitx's desktop app on macOS, in C: AppKit is spoken to through the Objective-C runtime, which is
 * a library of C functions, and both are opened when it starts. So it builds from any system
 * with nothing of Apple's but the C library. The engine is libkebitx_ffi.dylib, in the app's
 * Frameworks folder or next to the executable.
 *
 * What the window shows is in ui.c, drawn into memory with draw.c, text included: here it is put on
 * the screen, and what people do is passed on. Command does what Control does elsewhere.
 *
 *   kebitx-app [path] [--steps sp --capture out.bmp]
 *
 * for tests as on Linux (see x11.c): the capture is what AppKit drew, and it fails if that is not
 * what was drawn here.
 */
#include <dirent.h>
#include <dispatch/dispatch.h>
#include <dlfcn.h>
#include <errno.h>
#include <limits.h>
#include <mach-o/dyld.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

#include "draw.h"
#include "ui.h"
#include "watch.h"

/* ---------- the runtime, and AppKit through it ---------- */

typedef struct object *id;
typedef struct selector *SEL;
typedef void (*IMP)(void);
typedef struct {
    double x, y;
} Spot;
typedef struct {
    double x, y, w, h;
} Box;

static struct {
    void (*send)(void);
    void (*send_stret)(void); /* Intel only: for what does not fit in registers */
    id (*class)(const char *);
    SEL (*selector)(const char *);
    id (*new_class)(id, const char *, size_t);
    void (*register_class)(id);
    signed char (*add_method)(id, SEL, IMP, const char *);
    void *(*pool_push)(void);
    void (*pool_pop)(void *);
} objc;

static struct {
    void *(*space)(const void *name);
    void *(*bitmap)(void *data, size_t w, size_t h, size_t bits, size_t row, void *space, uint32_t info);
    void *(*image)(void *context);
    void (*draw_image)(void *context, Box where, void *image);
    void (*scale)(void *context, double x, double y);
    void (*quality)(void *context, int how);
    void (*image_free)(void *);
    void (*context_free)(void *);
    void *rgb;
} cg;

static SEL sel(const char *name) { return objc.selector(name); }
static id class(const char *name) { return objc.class(name); }

/* One for each shape of call: the arguments go where the method expects them. */
static id call(id on, const char *name) { return ((id(*)(id, SEL))objc.send)(on, sel(name)); }
static id call_id(id on, const char *name, const void *a) { return ((id(*)(id, SEL, const void *))objc.send)(on, sel(name), a); }
static id call_ids(id on, const char *name, const void *a, const void *b) { return ((id(*)(id, SEL, const void *, const void *))objc.send)(on, sel(name), a, b); }
static id call_long(id on, const char *name, long a) { return ((id(*)(id, SEL, long))objc.send)(on, sel(name), a); }
static void call_bool(id on, const char *name, int a) { ((void (*)(id, SEL, signed char))objc.send)(on, sel(name), (signed char)a); }
static long number(id on, const char *name) { return ((long (*)(id, SEL))objc.send)(on, sel(name)); }
static double real(id on, const char *name) { return ((double (*)(id, SEL))objc.send)(on, sel(name)); }
static Spot point(id on, const char *name) { return ((Spot(*)(id, SEL))objc.send)(on, sel(name)); }
static void call_size(id on, const char *name, double w, double h) { ((void (*)(id, SEL, Spot))objc.send)(on, sel(name), (Spot){w, h}); }
static Box box(id on, const char *name) {
#if defined(__x86_64__)
    return ((Box(*)(id, SEL))objc.send_stret)(on, sel(name));
#else
    return ((Box(*)(id, SEL))objc.send)(on, sel(name));
#endif
}

static id text(const char *utf8) { return call_id(class("NSString"), "stringWithUTF8String:", utf8); }
static const char *utf8(id string) { return string ? (const char *)call(string, "UTF8String") : NULL; }
static id list_of(id one) { return call_id(class("NSArray"), "arrayWithObject:", one); }

static int load_system(void) {
    void *runtime = dlopen("/usr/lib/libobjc.A.dylib", RTLD_NOW), *kit = dlopen("/System/Library/Frameworks/AppKit.framework/AppKit", RTLD_NOW);
    void *graphics = dlopen("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics", RTLD_NOW);
    if (!runtime || !kit || !graphics) return -1;
    *(void **)&objc.send = dlsym(runtime, "objc_msgSend");
    *(void **)&objc.send_stret = dlsym(runtime, "objc_msgSend_stret");
    *(void **)&objc.class = dlsym(runtime, "objc_getClass");
    *(void **)&objc.selector = dlsym(runtime, "sel_registerName");
    *(void **)&objc.new_class = dlsym(runtime, "objc_allocateClassPair");
    *(void **)&objc.register_class = dlsym(runtime, "objc_registerClassPair");
    *(void **)&objc.add_method = dlsym(runtime, "class_addMethod");
    *(void **)&objc.pool_push = dlsym(runtime, "objc_autoreleasePoolPush");
    *(void **)&objc.pool_pop = dlsym(runtime, "objc_autoreleasePoolPop");
    *(void **)&cg.space = dlsym(graphics, "CGColorSpaceCreateWithName");
    *(void **)&cg.bitmap = dlsym(graphics, "CGBitmapContextCreate");
    *(void **)&cg.image = dlsym(graphics, "CGBitmapContextCreateImage");
    *(void **)&cg.draw_image = dlsym(graphics, "CGContextDrawImage");
    *(void **)&cg.scale = dlsym(graphics, "CGContextScaleCTM");
    *(void **)&cg.quality = dlsym(graphics, "CGContextSetInterpolationQuality");
    *(void **)&cg.image_free = dlsym(graphics, "CGImageRelease");
    *(void **)&cg.context_free = dlsym(graphics, "CGContextRelease");
    const void **name = dlsym(graphics, "kCGColorSpaceSRGB");
    if (!objc.send || !objc.class || !objc.selector || !objc.new_class || !objc.register_class || !objc.add_method || !objc.pool_push || !objc.pool_pop || !cg.space || !cg.bitmap ||
        !cg.image || !cg.draw_image || !cg.scale || !cg.quality || !cg.image_free || !cg.context_free || !name)
        return -1;
#if defined(__x86_64__)
    if (!objc.send_stret) return -1;
#endif
    cg.rgb = cg.space(*name);
    return cg.rgb ? 0 : -1;
}

/* ---------- the app ---------- */

static struct {
    id app, window, view;
    void *engine;
    uint32_t *pixels;
    int w, h;
    float scale;
    int ticking, leaving;
    char *waiting; /* a file to open when the engine is done with another */
    const char *path, *steps, *with, *capture_to;
} app;

static void settle(void);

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
    pthread_attr_t how;
    pthread_attr_init(&how);
    pthread_attr_setdetachstate(&how, PTHREAD_CREATE_DETACHED);
    pthread_attr_setstacksize(&how, 8u << 20); /* threads have half a megabyte here */
    int out = pthread_create(&thread, &how, run_task, task);
    pthread_attr_destroy(&how);
    if (out != 0) free(task);
    return out;
}

static void next_step(void);

static void on_note(void *note) {
    ui_note(note);
    if (app.waiting && !ui_busy()) {
        ui_open(app.waiting);
        free(app.waiting);
        app.waiting = NULL;
    }
    next_step();
    settle();
}

static void post(void *note) { dispatch_async_f(dispatch_get_main_queue(), note, on_note); }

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

/* In the Finder: a folder opened, a file chosen in its own. */
static void show(const char *path) {
    struct stat st;
    if (stat(path, &st) != 0) return;
    id url = call_id(class("NSURL"), "fileURLWithPath:", text(path)), finder = call(class("NSWorkspace"), "sharedWorkspace");
    if (S_ISDIR(st.st_mode)) call_id(finder, "openURL:", url);
    else call_id(finder, "activateFileViewerSelectingURLs:", list_of(url));
}

#define PLAIN_TEXT "public.utf8-plain-text"

static void copy(const char *words) {
    id board = call(class("NSPasteboard"), "generalPasteboard");
    call(board, "clearContents");
    call_ids(board, "setString:forType:", text(words), text(PLAIN_TEXT));
}

static void paste(void) {
    const char *words = utf8(call_id(call(class("NSPasteboard"), "generalPasteboard"), "stringForType:", text(PLAIN_TEXT)));
    if (words) ui_text(words, strlen(words));
}

static int make_folder(const char *folder) { return mkdir(folder, 0755) == 0 || errno == EEXIST ? 0 : -1; }

static void open_path(const char *path) {
    if (!path || !*path) return;
    if (ui_busy()) {
        free(app.waiting);
        app.waiting = strdup(path);
    } else {
        ui_open(path);
    }
    settle();
}

/* ---------- the picture, on the screen ---------- */

/* 0xRRGGBB in memory as this processor has it, and the byte on top unused */
#define PIXELS ((2u << 12) | 6u)

static int fit(void) {
    Box b = box(app.view, "bounds");
    double scale = real(app.window, "backingScaleFactor");
    if (app.capture_to) scale = 1;
    int w = (int)(b.w * scale + 0.5), h = (int)(b.h * scale + 0.5);
    if (w < 1 || h < 1 || w > 16384 || h > 16384) return -1;
    if (w != app.w || h != app.h || !app.pixels) {
        free(app.pixels);
        app.pixels = malloc((size_t)w * (size_t)h * 4);
        app.w = w;
        app.h = h;
    }
    if (app.scale != (float)scale) ui_scale(app.scale = (float)scale);
    return app.pixels ? 0 : -1;
}

static void on_draw(id self, SEL cmd, Box dirty) {
    (void)self;
    (void)cmd;
    (void)dirty;
    if (fit() != 0) return;
    ui_draw(app.pixels, app.w, app.h);
    void *to = (void *)call(call(class("NSGraphicsContext"), "currentContext"), "CGContext");
    void *from = cg.bitmap(app.pixels, (size_t)app.w, (size_t)app.h, 8, (size_t)app.w * 4, cg.rgb, PIXELS);
    void *image = from ? cg.image(from) : NULL;
    if (image && to) {
        cg.quality(to, 1); /* pixel for pixel */
        cg.draw_image(to, box(app.view, "bounds"), image);
    }
    if (image) cg.image_free(image);
    if (from) cg.context_free(from);
}

static void on_tick(void *nothing) {
    (void)nothing;
    app.ticking = 0;
    ui_tick();
    settle();
}

/* After anything happens: what changed is drawn, and while the engine works it is called again. */
static void settle(void) {
    if (app.leaving) return;
    if (ui_closing()) {
        app.leaving = 1;
        call_id(app.app, "terminate:", NULL);
        return;
    }
    if (ui_dirty()) call_bool(app.view, "setNeedsDisplay:", 1);
    int wait = ui_wait();
    if (wait && !app.ticking) {
        app.ticking = 1;
        dispatch_after_f(dispatch_time(DISPATCH_TIME_NOW, wait * (int64_t)NSEC_PER_MSEC), dispatch_get_main_queue(), NULL, on_tick);
    }
}

/* AppKit draws the view into memory, and that is saved: it has to be what was drawn here. */
static int save_capture(const char *path) {
    if (fit() != 0) return 3;
    size_t count = (size_t)app.w * (size_t)app.h, need = count * 4;
    uint32_t *drawn = calloc(count, 4);
    void *to = drawn ? cg.bitmap(drawn, (size_t)app.w, (size_t)app.h, 8, (size_t)app.w * 4, cg.rgb, PIXELS) : NULL;
    if (!to) return 3;
    id context = ((id(*)(id, SEL, void *, signed char))objc.send)(class("NSGraphicsContext"), sel("graphicsContextWithCGContext:flipped:"), to, 0);
    ((void (*)(id, SEL, Box, id))objc.send)(app.view, sel("displayRectIgnoringOpacity:inContext:"), box(app.view, "bounds"), context);
    size_t unlike = 0, inked = 0;
    for (size_t i = 0; i < count; i++) {
        unlike += ((drawn[i] ^ app.pixels[i]) & 0xFFFFFF) != 0;
        inked += app.pixels[i] != app.pixels[0];
    }
    int result = !inked ? 3 : unlike ? 6 : 0;
    if (unlike) fprintf(stderr, "kebitx-app: %zu of %zu pixels of the window are not the ones drawn\n", unlike, count);
    unsigned char head[54] = {'B', 'M'};
    uint32_t total = (uint32_t)(54 + need), off = 54, w = (uint32_t)app.w, h = (uint32_t)-app.h;
    memcpy(head + 2, &total, 4);
    memcpy(head + 10, &off, 4);
    head[14] = 40;
    memcpy(head + 18, &w, 4);
    memcpy(head + 22, &h, 4);
    head[26] = 1;
    head[28] = 32;
    FILE *f = fopen(path, "wb");
    if (!f || fwrite(head, 54, 1, f) != 1 || fwrite(drawn, need, 1, f) != 1) result = 3;
    if (f && fclose(f) != 0) result = 3;
    cg.context_free(to);
    free(drawn);
    return result;
}

/* Tests: the next step, or the capture when there are none left. */
static void next_step(void) {
    while (app.capture_to && !ui_busy()) {
        if (!app.steps || !*app.steps) exit(save_capture(app.capture_to));
        if (fit() == 0) ui_draw(app.pixels, app.w, app.h); /* where everything is */
        ui_step(*app.steps++, app.with);
    }
}

/* ---------- what people do ---------- */

static void where(id event, int *x, int *y) {
    Spot p = point(event, "locationInWindow"); /* from the bottom, in points; the view fills the window */
    *x = (int)(p.x * app.scale);
    *y = app.h - 1 - (int)(p.y * app.scale);
}

static void on_mouse_down(id self, SEL cmd, id event) {
    (void)self;
    (void)cmd;
    int x, y;
    where(event, &x, &y);
    ui_mouse_down(x, y, (uint32_t)(real(event, "timestamp") * 1000));
    settle();
}

static void on_other_down(id self, SEL cmd, id event) {
    (void)self;
    (void)cmd;
    int x, y;
    where(event, &x, &y);
    ui_grab(x, y);
    settle();
}

/* Two fingers on the trackpad, closer or farther apart. */
static void on_magnify(id self, SEL cmd, id event) {
    (void)self;
    (void)cmd;
    int x, y;
    where(event, &x, &y);
    ui_pinch(x, y, 1, 1);
    ui_pinch(x, y, 1 + real(event, "magnification"), 0);
    settle();
}

static void on_mouse_up(id self, SEL cmd, id event) {
    (void)self;
    (void)cmd;
    int x, y;
    where(event, &x, &y);
    ui_mouse_up(x, y);
    settle();
}

static void on_mouse_move(id self, SEL cmd, id event) {
    (void)self;
    (void)cmd;
    int x, y;
    where(event, &x, &y);
    ui_mouse_move(x, y);
    settle();
}

static void on_scroll(id self, SEL cmd, id event) {
    (void)self;
    (void)cmd;
    static double rest;
    int x, y;
    where(event, &x, &y);
    /* a trackpad tells small distances, in points; a wheel, lines */
    double d = real(event, "scrollingDeltaY"), step = (number(event, "hasPreciseScrollingDeltas") & 0xFF) ? 90 : 1;
    rest += d / step;
    int whole = (int)rest;
    if (!whole && step == 1 && d != 0) whole = d > 0 ? 1 : -1;
    if (!whole) return;
    rest = 0;
    ui_wheel(x, y, -whole);
    settle();
}

static void on_key(id self, SEL cmd, id event) {
    (void)self;
    (void)cmd;
    static const struct {
        int code, key;
    } keys[] = {{36, KEY_ENTER}, {76, KEY_ENTER}, {48, KEY_TAB},  {51, KEY_BACK},     {53, KEY_ESCAPE},     {117, KEY_DELETE}, {115, KEY_HOME},
                {119, KEY_END},  {123, KEY_LEFT}, {124, KEY_RIGHT}, {125, KEY_DOWN}, {126, KEY_UP}, {116, KEY_PAGE_UP}, {121, KEY_PAGE_DOWN}, {96, KEY_F5}};
    int code = (int)(number(event, "keyCode") & 0xFFFF);
    unsigned long held = (unsigned long)number(event, "modifierFlags");
    int shift = (held >> 17) & 1, command = ((held >> 20) & 1) || ((held >> 18) & 1);
    for (size_t i = 0; i < sizeof(keys) / sizeof(keys[0]); i++) {
        if (keys[i].code != code) continue;
        ui_key(keys[i].key, 0, command, shift);
        settle();
        return;
    }
    const char *letters = utf8(call(event, command ? "charactersIgnoringModifiers" : "characters"));
    if (!letters || !*letters) return;
    if (command) {
        char c = letters[0] >= 'A' && letters[0] <= 'Z' ? (char)(letters[0] + 32) : letters[0];
        if (c == 'r') ui_key(KEY_F5, 0, 0, 0);
        else if (c >= 'a' && c <= 'z') ui_key(KEY_LETTER, c, 1, shift);
    } else if ((unsigned char)letters[0] != 0xEF) { /* the keys with no letter are in U+F700 on */
        ui_text(letters, strlen(letters));
    }
    settle();
}

static signed char yes(id self, SEL cmd) {
    (void)self;
    (void)cmd;
    return 1;
}

static void on_screen_change(id self, SEL cmd) {
    (void)self;
    (void)cmd;
    call_bool(app.view, "setNeedsDisplay:", 1);
}

static unsigned long on_drag(id self, SEL cmd, id info) {
    (void)self;
    (void)cmd;
    (void)info;
    return 1; /* a copy: what is dropped stays where it was */
}

static signed char on_drop(id self, SEL cmd, id info) {
    (void)self;
    (void)cmd;
    id words = call_id(call(info, "draggingPasteboard"), "stringForType:", text("public.file-url"));
    id url = words ? call_id(class("NSURL"), "URLWithString:", words) : NULL;
    id file = url ? call(url, "filePathURL") : NULL; /* it may be told by number, not by name */
    const char *path = file ? utf8(call(file, "path")) : NULL;
    if (!path) return 0;
    open_path(path);
    return 1;
}

static signed char on_open_file(id self, SEL cmd, id sender, id name) {
    (void)self;
    (void)cmd;
    (void)sender;
    const char *path = utf8(name);
    /* what came on the command line is told here again */
    if (path && !app.capture_to && !(app.path && strcmp(path, app.path) == 0)) open_path(path);
    return 1;
}

static signed char on_window_close(id self, SEL cmd, id sender) {
    (void)self;
    (void)cmd;
    (void)sender;
    /* closing the window is leaving, which may have to wait */
    call_id(app.app, "terminate:", NULL);
    return 0;
}

static unsigned long on_leave(id self, SEL cmd, id sender) {
    (void)self;
    (void)cmd;
    (void)sender;
    if (app.leaving || ui_close()) return 1;
    settle();
    return 0;
}

/* ---------- start ---------- */

static id make_class(const char *parent, const char *name) { return objc.new_class(class(parent), name, 0); }

static id make_view(void) {
    id c = make_class("NSView", "KebitxView");
    objc.add_method(c, sel("drawRect:"), (IMP)on_draw, "v@:{CGRect={CGPoint=dd}{CGSize=dd}}");
    objc.add_method(c, sel("acceptsFirstResponder"), (IMP)yes, "c@:");
    objc.add_method(c, sel("isOpaque"), (IMP)yes, "c@:");
    objc.add_method(c, sel("mouseDown:"), (IMP)on_mouse_down, "v@:@");
    objc.add_method(c, sel("mouseUp:"), (IMP)on_mouse_up, "v@:@");
    objc.add_method(c, sel("mouseMoved:"), (IMP)on_mouse_move, "v@:@");
    objc.add_method(c, sel("mouseDragged:"), (IMP)on_mouse_move, "v@:@");
    static const char *const others[2][3] = {{"otherMouseDown:", "otherMouseUp:", "otherMouseDragged:"}, {"rightMouseDown:", "rightMouseUp:", "rightMouseDragged:"}};
    for (int i = 0; i < 2; i++) {
        objc.add_method(c, sel(others[i][0]), (IMP)on_other_down, "v@:@");
        objc.add_method(c, sel(others[i][1]), (IMP)on_mouse_up, "v@:@");
        objc.add_method(c, sel(others[i][2]), (IMP)on_mouse_move, "v@:@");
    }
    objc.add_method(c, sel("magnifyWithEvent:"), (IMP)on_magnify, "v@:@");
    objc.add_method(c, sel("scrollWheel:"), (IMP)on_scroll, "v@:@");
    objc.add_method(c, sel("keyDown:"), (IMP)on_key, "v@:@");
    objc.add_method(c, sel("viewDidChangeBackingProperties"), (IMP)on_screen_change, "v@:");
    objc.add_method(c, sel("draggingEntered:"), (IMP)on_drag, "Q@:@");
    objc.add_method(c, sel("draggingUpdated:"), (IMP)on_drag, "Q@:@");
    objc.add_method(c, sel("performDragOperation:"), (IMP)on_drop, "c@:@");
    objc.register_class(c);
    return call(call(c, "alloc"), "init");
}

static id make_delegate(void) {
    id c = make_class("NSObject", "KebitxDelegate");
    objc.add_method(c, sel("application:openFile:"), (IMP)on_open_file, "c@:@@");
    objc.add_method(c, sel("applicationShouldTerminate:"), (IMP)on_leave, "Q@:@");
    objc.add_method(c, sel("windowShouldClose:"), (IMP)on_window_close, "c@:@");
    objc.register_class(c);
    return call(call(c, "alloc"), "init");
}

static id menu_item(id menu, const char *title, const char *action, const char *key) {
    return ((id(*)(id, SEL, id, SEL, id))objc.send)(menu, sel("addItemWithTitle:action:keyEquivalent:"), text(title), action ? sel(action) : NULL, text(key));
}

/* Only what every app has: the rest is in the window. */
static void make_menu(void) {
    id bar = call(call(class("NSMenu"), "alloc"), "init"), menu = call(call(class("NSMenu"), "alloc"), "init");
    menu_item(menu, "Hide Kebitx", "hide:", "h");
    menu_item(menu, "Minimize", "performMiniaturize:", "m");
    menu_item(menu, "Quit Kebitx", "terminate:", "q");
    call_id(menu_item(bar, "Kebitx", NULL, ""), "setSubmenu:", menu);
    call_id(app.app, "setMainMenu:", bar);
}

static void make_window(void) {
    Box frame = {0, 0, 1224, 801};
    id screen = call(class("NSScreen"), "mainScreen");
    if (screen && !app.capture_to) {
        Box room = box(screen, "visibleFrame");
        if (frame.w > room.w) frame.w = room.w;
        if (frame.h > room.h - 30) frame.h = room.h - 30; /* its title */
    }
    /* with a title, and it can be closed, minimized and resized; drawn through memory */
    app.window = ((id(*)(id, SEL, Box, unsigned long, unsigned long, signed char))objc.send)(call(class("NSWindow"), "alloc"), sel("initWithContentRect:styleMask:backing:defer:"), frame, 15ul, 2ul, 0);
    call_bool(app.window, "setReleasedWhenClosed:", 0);
    call_id(app.window, "setTitle:", text("Kebitx"));
    call_size(app.window, "setContentMinSize:", 380, 560);
    call_bool(app.window, "setAcceptsMouseMovedEvents:", 1);
    app.view = make_view();
    call_id(app.window, "setContentView:", app.view);
    call_id(app.view, "registerForDraggedTypes:", list_of(text("public.file-url")));
    call_id(app.window, "makeFirstResponder:", app.view);
    call(app.window, "center");
}

static int load_fonts(void) {
    static const char *const regular[] = {"Supplemental/Arial.ttf", "Helvetica.ttc", "HelveticaNeue.ttc", "SFNS.ttf", NULL};
    static const char *const bold[] = {"Supplemental/Arial Bold.ttf", "SFNS.ttf", NULL};
    static const char *const wide[] = {"Supplemental/Arial Unicode.ttf", "Hiragino Sans GB.ttc", "STHeiti Light.ttc", "PingFang.ttc", NULL};
    const char *const *all[] = {regular, bold, wide};
    const char *named = getenv("KEBITX_FONT");
    int found = named && font_add(FACE_REGULAR, named) == 0;
    for (int k = 0; k < 3; k++) {
        for (const char *const *name = all[k]; *name; name++) {
            char path[PATH_MAX];
            snprintf(path, sizeof(path), "/System/Library/Fonts/%s", *name);
            if (font_add(k == 1 ? FACE_BOLD : FACE_REGULAR, path) != 0) continue;
            found |= k != 1;
            break;
        }
    }
    return found ? 0 : -1;
}

static void *load_engine(void) {
    char here[PATH_MAX], real_one[PATH_MAX], path[PATH_MAX + 64];
    uint32_t size = sizeof(here);
    if (_NSGetExecutablePath(here, &size) != 0 || !realpath(here, real_one)) return NULL;
    char *slash = strrchr(real_one, '/');
    if (!slash) return NULL;
    *slash = '\0';
    static const char *const places[] = {"../Frameworks/", ""};
    for (int i = 0; i < 2; i++) {
        snprintf(path, sizeof(path), "%s/%slibkebitx_ffi.dylib", real_one, places[i]);
        void *engine = dlopen(path, RTLD_NOW | RTLD_LOCAL);
        if (engine) return engine;
    }
    fprintf(stderr, "kebitx-app: %s\n", dlerror());
    return NULL;
}

static void begin(void *nothing) {
    (void)nothing;
    if (app.waiting) { /* what it was started to open was told already */
        ui_open(app.waiting);
        free(app.waiting);
        app.waiting = NULL;
    } else if (!ui_busy()) {
        ui_open(app.path);
    }
    next_step();
    settle();
}

int main(int argc, char **argv) {
    const char *forced_language = NULL, *forced_theme = NULL;
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--capture") == 0 && i + 1 < argc) app.capture_to = argv[++i];
        else if (strcmp(argv[i], "--steps") == 0 && i + 1 < argc) app.steps = argv[++i];
        else if (strcmp(argv[i], "--package-to") == 0 && i + 1 < argc) app.with = argv[++i];
        else if (strcmp(argv[i], "--lang") == 0 && i + 1 < argc) forced_language = argv[++i];
        else if (strcmp(argv[i], "--theme") == 0 && i + 1 < argc) forced_theme = argv[++i];
        else if (strncmp(argv[i], "-psn", 4) != 0) app.path = argv[i]; /* older systems tell their own number */
    }
    if (load_system() != 0) {
        fprintf(stderr, "kebitx-app: AppKit cannot be opened\n");
        return 4;
    }
    void *pool = objc.pool_push();
    if (load_fonts() != 0) {
        fprintf(stderr, "kebitx-app: no font found: name a TrueType one in KEBITX_FONT\n");
        return 5;
    }
    app.app = call(class("NSApplication"), "sharedApplication");
    call_long(app.app, "setActivationPolicy:", 0);
    id delegate = make_delegate();
    call_id(app.app, "setDelegate:", delegate);
    make_menu();
    make_window();
    call_id(app.window, "setDelegate:", delegate);

    const char *home = getenv("HOME");
    static char settings[PATH_MAX];
    if (home && !app.capture_to) snprintf(settings, sizeof(settings), "%s/Library/Application Support/kebitx", home);
    char language[3] = "en";
    const char *first = utf8(call(call(class("NSLocale"), "preferredLanguages"), "firstObject"));
    if (first && strlen(first) >= 2) memcpy(language, first, 2);
    app.engine = load_engine();
    app.scale = app.capture_to ? 1 : (float)real(app.window, "backingScaleFactor");
    const System system = {.symbol = symbol, .start = start, .post = post, .list = list, .show = show, .copy = copy, .paste = paste, .home = home ? home : "/",
                           .settings = settings[0] ? settings : NULL, .make_folder = make_folder, .watch = watch_read};
    if (ui_start(&system, app.capture_to ? "en" : language, app.scale) != 0 && app.capture_to) return 2;
    ui_force(forced_language, forced_theme);
    call_id(app.window, "makeKeyAndOrderFront:", NULL);
    call_bool(app.app, "activateIgnoringOtherApps:", !app.capture_to);
    dispatch_async_f(dispatch_get_main_queue(), NULL, begin);
    call(app.app, "run");
    objc.pool_pop(pool);
    return 0;
}
