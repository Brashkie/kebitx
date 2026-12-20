/* kebitx's app on Android, in C with no Java of its own: the system's NativeActivity calls it, and
 * what only Java offers (permissions, the clipboard, other apps' files) is asked through JNI.
 * The engine is libkebitx_ffi.so, in the same package.
 *
 * What the window shows is in ../../desktop/src/ui.c, drawn into memory with draw.c: here it is put
 * on the screen, and what fingers do is passed on. Everything here runs on the main thread, but
 * the engine's work and `post`.
 */
#define _GNU_SOURCE
#include <android/configuration.h>
#include <android/input.h>
#include <android/log.h>
#include <android/looper.h>
#include <android/native_activity.h>
#include <android/native_window.h>
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <jni.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/timerfd.h>
#include <unistd.h>

#include "draw.h"
#include "ui.h"
#include "watch.h"

#define SHARED "/storage/emulated/0"
#define LOG(...) __android_log_print(ANDROID_LOG_INFO, "kebitx", __VA_ARGS__)

static struct {
    ANativeActivity *activity; /* the last one created: the others are on their way out */
    ANativeWindow *window;
    AInputQueue *queue;
    uint32_t *pixels;
    int w, h;
    ARect content;
    int started, notes[2], timer, every;
    void *engine;
    char settings[1024];
    char *waiting; /* a file to open when the engine is done with another */
    float scale;
} app;

/* ---------- Java ---------- */

/* A call that failed leaves an exception, and none can be pending at the next. */
static int failed(JNIEnv *env) {
    if (!(*env)->ExceptionCheck(env)) return 0;
    (*env)->ExceptionClear(env);
    return 1;
}

static JNIEnv *java(void) { return app.activity->env; }
static jobject me(void) { return app.activity->clazz; }

/* Calls a method that gives an object; NULL if there is none, or it fails. */
static jobject ask(JNIEnv *env, jobject on, const char *name, const char *type, ...) {
    if (!on) return NULL;
    jclass class = (*env)->GetObjectClass(env, on);
    jmethodID method = (*env)->GetMethodID(env, class, name, type);
    (*env)->DeleteLocalRef(env, class);
    if (failed(env) || !method) return NULL;
    va_list list;
    va_start(list, type);
    jobject out = (*env)->CallObjectMethodV(env, on, method, list);
    va_end(list);
    return failed(env) ? NULL : out;
}

/* The same for one that gives a number, or whether something is so. */
static int ask_int(JNIEnv *env, jobject on, const char *name, const char *type, ...) {
    if (!on) return 0;
    jclass class = (*env)->GetObjectClass(env, on);
    jmethodID method = (*env)->GetMethodID(env, class, name, type);
    (*env)->DeleteLocalRef(env, class);
    if (failed(env) || !method) return 0;
    va_list list;
    va_start(list, type);
    size_t n = strlen(type);
    int out = 0;
    if (type[n - 1] == 'Z') out = (*env)->CallBooleanMethodV(env, on, method, list);
    else if (type[n - 1] == 'V') (*env)->CallVoidMethodV(env, on, method, list), out = 1;
    else out = (*env)->CallIntMethodV(env, on, method, list);
    va_end(list);
    return failed(env) ? 0 : out;
}

static jobject ask_class(JNIEnv *env, const char *class_name, const char *name, const char *type, ...) {
    jclass class = (*env)->FindClass(env, class_name);
    if (failed(env) || !class) return NULL;
    jmethodID method = (*env)->GetStaticMethodID(env, class, name, type);
    if (failed(env) || !method) return NULL;
    va_list list;
    va_start(list, type);
    jobject out = (*env)->CallStaticObjectMethodV(env, class, method, list);
    va_end(list);
    return failed(env) ? NULL : out;
}

static jobject make(JNIEnv *env, const char *class_name, const char *type, ...) {
    jclass class = (*env)->FindClass(env, class_name);
    if (failed(env) || !class) return NULL;
    jmethodID method = (*env)->GetMethodID(env, class, "<init>", type);
    if (failed(env) || !method) return NULL;
    va_list list;
    va_start(list, type);
    jobject out = (*env)->NewObjectV(env, class, method, list);
    va_end(list);
    return failed(env) ? NULL : out;
}

/* Java's strings are UTF-16: JNI's own UTF-8 is another one, and breaks on what is past 65535. */
static jstring to_java(JNIEnv *env, const char *text) {
    size_t n = strlen(text), count = 0;
    jchar *out = malloc((n + 1) * sizeof(jchar));
    if (!out) return NULL;
    for (size_t i = 0; i < n;) {
        unsigned char b = (unsigned char)text[i];
        int more = b < 0x80 ? 0 : b >= 0xF0 ? 3 : b >= 0xE0 ? 2 : b >= 0xC2 ? 1 : -1;
        uint32_t c = more <= 0 ? b : b & (0x3Fu >> more);
        if (more < 0 || i + (size_t)more >= n + 0u + (more == 0)) c = '?', more = 0;
        for (int k = 1; k <= more; k++) c = c << 6 | ((unsigned char)text[i + (size_t)k] & 0x3F);
        i += (size_t)more + 1;
        if (c > 0xFFFF) {
            out[count++] = (jchar)(0xD800 + ((c - 0x10000) >> 10));
            out[count++] = (jchar)(0xDC00 + ((c - 0x10000) & 0x3FF));
        } else {
            out[count++] = (jchar)c;
        }
    }
    jstring made = (*env)->NewString(env, out, (jsize)count);
    free(out);
    return failed(env) ? NULL : made;
}

static char *from_java(JNIEnv *env, jstring text) {
    if (!text) return NULL;
    jsize n = (*env)->GetStringLength(env, text);
    const jchar *in = (*env)->GetStringChars(env, text, NULL);
    char *out = in ? malloc((size_t)n * 3 + 1) : NULL;
    size_t at = 0;
    for (jsize i = 0; out && i < n; i++) {
        uint32_t c = in[i];
        if (c >= 0xD800 && c < 0xDC00 && i + 1 < n && in[i + 1] >= 0xDC00 && in[i + 1] < 0xE000) c = 0x10000 + ((c - 0xD800) << 10) + (in[++i] - 0xDC00u);
        int more = c < 0x80 ? 0 : c < 0x800 ? 1 : c < 0x10000 ? 2 : 3;
        static const unsigned char lead[] = {0, 0xC0, 0xE0, 0xF0};
        out[at++] = (char)(lead[more] | (c >> (6 * more)));
        while (more--) out[at++] = (char)(0x80 | ((c >> (6 * more)) & 0x3F));
    }
    if (out) out[at] = '\0';
    if (in) (*env)->ReleaseStringChars(env, text, in);
    return out;
}

/* ---------- what the window asks for ---------- */

static void *symbol(const char *name) { return app.engine ? dlsym(app.engine, name) : NULL; }

typedef struct {
    void (*work)(void *);
    void *arg;
} Work;

static void *run(void *arg) {
    Work w = *(Work *)arg;
    free(arg);
    w.work(w.arg);
    return NULL;
}

static int start(void (*work)(void *), void *arg) {
    Work *w = malloc(sizeof(Work));
    if (!w) return -1;
    *w = (Work){work, arg};
    pthread_t thread;
    pthread_attr_t how;
    pthread_attr_init(&how);
    pthread_attr_setdetachstate(&how, PTHREAD_CREATE_DETACHED);
    pthread_attr_setstacksize(&how, 8u << 20); /* Android gives threads one megabyte */
    int out = pthread_create(&thread, &how, run, w);
    pthread_attr_destroy(&how);
    if (out != 0) free(w);
    return out;
}

static void post(void *note) {
    while (write(app.notes[1], &note, sizeof(note)) < 0 && errno == EINTR) {}
}

static int list(const char *folder, void (*each)(void *, const char *, int), void *to) {
    DIR *d = opendir(folder);
    if (!d) return -1;
    for (struct dirent *e; each && (e = readdir(d));) {
        char full[8192];
        struct stat st;
        if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
        snprintf(full, sizeof(full), "%s/%s", folder, e->d_name);
        if (stat(full, &st) == 0) each(to, e->d_name, S_ISDIR(st.st_mode));
    }
    closedir(d);
    return 0;
}

static int make_folder(const char *folder) { return mkdir(folder, 0700); }

static int start_activity(JNIEnv *env, jobject intent) { return intent && ask_int(env, me(), "startActivity", "(Landroid/content/Intent;)V", intent); }

static jobject uri_of(JNIEnv *env, const char *text) { return ask_class(env, "android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", to_java(env, text)); }

/* In the system's own file manager, which only knows the storage everyone shares. */
static void show(const char *path) {
    JNIEnv *env = java();
    if ((*env)->PushLocalFrame(env, 32) != 0) return;
    struct stat st;
    char folder[4096], uri[13000] = "content://com.android.externalstorage.documents/document/primary%3A";
    snprintf(folder, sizeof(folder), "%s", path);
    if (stat(folder, &st) == 0 && !S_ISDIR(st.st_mode) && strrchr(folder, '/')) *strrchr(folder, '/') = '\0';
    size_t shared = strlen(SHARED), at = strlen(uri);
    if (strncmp(folder, SHARED, shared) == 0) {
        for (const char *p = folder + shared + (folder[shared] == '/'); *p && at + 4 < sizeof(uri); p++) {
            int plain = (*p >= 'a' && *p <= 'z') || (*p >= 'A' && *p <= 'Z') || (*p >= '0' && *p <= '9');
            at += (size_t)snprintf(uri + at, sizeof(uri) - at, plain ? "%c" : "%%%02X", plain ? *p : (unsigned char)*p);
        }
        jobject intent = make(env, "android/content/Intent", "(Ljava/lang/String;)V", to_java(env, "android.intent.action.VIEW"));
        ask(env, intent, "setDataAndType", "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;", uri_of(env, uri), to_java(env, "vnd.android.document/directory"));
        start_activity(env, intent);
    }
    (*env)->PopLocalFrame(env, NULL);
}

static jobject service(JNIEnv *env, const char *name) { return ask(env, me(), "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", to_java(env, name)); }

static void copy(const char *text) {
    JNIEnv *env = java();
    if ((*env)->PushLocalFrame(env, 32) != 0) return;
    jobject clip = ask_class(env, "android/content/ClipData", "newPlainText", "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;", to_java(env, "Kebitx"),
                             to_java(env, text));
    if (clip) ask_int(env, service(env, "clipboard"), "setPrimaryClip", "(Landroid/content/ClipData;)V", clip);
    (*env)->PopLocalFrame(env, NULL);
}

static void paste(void) {
    JNIEnv *env = java();
    if ((*env)->PushLocalFrame(env, 32) != 0) return;
    jobject clip = ask(env, service(env, "clipboard"), "getPrimaryClip", "()Landroid/content/ClipData;");
    jobject item = ask(env, clip, "getItemAt", "(I)Landroid/content/ClipData$Item;", 0);
    jobject words = ask(env, item, "coerceToText", "(Landroid/content/Context;)Ljava/lang/CharSequence;", me());
    char *text = from_java(env, (jstring)ask(env, words, "toString", "()Ljava/lang/String;"));
    if (text) ui_text(text, strlen(text));
    free(text);
    (*env)->PopLocalFrame(env, NULL);
}

static void keyboard(int up) {
    JNIEnv *env = java();
    if ((*env)->PushLocalFrame(env, 32) != 0) return;
    jobject window = ask(env, me(), "getWindow", "()Landroid/view/Window;"), view = ask(env, window, "getDecorView", "()Landroid/view/View;"), hand = service(env, "input_method");
    if (up) {
        if (view) ask_int(env, hand, "showSoftInput", "(Landroid/view/View;I)Z", view, 0);
    } else {
        jobject token = ask(env, view, "getWindowToken", "()Landroid/os/IBinder;");
        if (token) ask_int(env, hand, "hideSoftInputFromWindow", "(Landroid/os/IBinder;I)Z", token, 0);
    }
    (*env)->PopLocalFrame(env, NULL);
}

/* May the files everyone shares be read and written? Since Android 11 that is a switch in the
 * system's settings; before it, a question. */
static int access_files(int asking) {
    JNIEnv *env = java();
    if ((*env)->PushLocalFrame(env, 32) != 0) return 0;
    int can = 0;
    if (app.activity->sdkVersion >= 30) {
        jclass class = (*env)->FindClass(env, "android/os/Environment");
        jmethodID method = failed(env) ? NULL : (*env)->GetStaticMethodID(env, class, "isExternalStorageManager", "()Z");
        if (!failed(env) && method) can = (*env)->CallStaticBooleanMethod(env, class, method);
        if (failed(env)) can = 0;
        if (asking && !can) {
            char uri[300] = "package:";
            char *name = from_java(env, (jstring)ask(env, me(), "getPackageName", "()Ljava/lang/String;"));
            if (name) strncat(uri, name, 256);
            free(name);
            jobject intent = make(env, "android/content/Intent", "(Ljava/lang/String;Landroid/net/Uri;)V", to_java(env, "android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION"), uri_of(env, uri));
            /* some makers left out the page for one app */
            if (!start_activity(env, intent)) start_activity(env, make(env, "android/content/Intent", "(Ljava/lang/String;)V", to_java(env, "android.settings.MANAGE_ALL_FILES_ACCESS_PERMISSION")));
        }
    } else {
        jstring write = to_java(env, "android.permission.WRITE_EXTERNAL_STORAGE");
        can = ask_int(env, me(), "checkCallingOrSelfPermission", "(Ljava/lang/String;)I", write) == 0;
        if (asking && !can) {
            jobjectArray all = (*env)->NewObjectArray(env, 1, (*env)->FindClass(env, "java/lang/String"), write);
            if (!failed(env) && all) ask_int(env, me(), "requestPermissions", "([Ljava/lang/String;I)V", all, 1);
        }
    }
    (*env)->PopLocalFrame(env, NULL);
    return can;
}

/* ---------- files other apps open with this one ---------- */

/* The name another app gives its file, with nothing in it that is not a name. */
static void name_of(JNIEnv *env, jobject resolver, jobject uri, char *out, size_t room) {
    char *name = NULL;
    jobject cursor = ask(env, resolver, "query", "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;", uri, NULL, NULL, NULL, NULL);
    if (cursor && ask_int(env, cursor, "moveToFirst", "()Z")) {
        int column = ask_int(env, cursor, "getColumnIndex", "(Ljava/lang/String;)I", to_java(env, "_display_name"));
        if (column >= 0) name = from_java(env, (jstring)ask(env, cursor, "getString", "(I)Ljava/lang/String;", column));
    }
    if (cursor) ask_int(env, cursor, "close", "()V");
    if (!name) name = from_java(env, (jstring)ask(env, uri, "getLastPathSegment", "()Ljava/lang/String;"));
    const char *last = name && strrchr(name, '/') ? strrchr(name, '/') + 1 : name;
    snprintf(out, room, "%s", last && *last && *last != '.' ? last : "pack.mcpack");
    for (char *p = out; *p; p++)
        if (strchr("\\:*?\"<>|\n\r\t", *p)) *p = '_';
    if (!strrchr(out, '.')) strncat(out, ".mcpack", room - strlen(out) - 1);
    free(name);
}

static int copy_into(int from, const char *path) {
    int to = open(path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600), ok = to >= 0;
    static char buffer[1 << 16];
    while (ok) {
        ssize_t n = read(from, buffer, sizeof(buffer));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) {
            ok = n == 0;
            break;
        }
        for (ssize_t at = 0; ok && at < n;) {
            ssize_t m = write(to, buffer + at, (size_t)(n - at));
            if (m > 0) at += m;
            else if (errno != EINTR) ok = 0;
        }
    }
    if (to >= 0 && close(to) != 0) ok = 0;
    return ok ? 0 : -1;
}

/* What this was started to open, if anything: its path, in new memory. */
static char *asked_to_open(void) {
    JNIEnv *env = java();
    if ((*env)->PushLocalFrame(env, 48) != 0) return NULL;
    char *out = NULL;
    jobject intent = ask(env, me(), "getIntent", "()Landroid/content/Intent;"), uri = ask(env, intent, "getData", "()Landroid/net/Uri;");
    if (!uri) uri = ask(env, intent, "getParcelableExtra", "(Ljava/lang/String;)Landroid/os/Parcelable;", to_java(env, "android.intent.extra.STREAM"));
    char *scheme = from_java(env, (jstring)ask(env, uri, "getScheme", "()Ljava/lang/String;"));
    if (scheme && strcmp(scheme, "file") == 0) {
        out = from_java(env, (jstring)ask(env, uri, "getPath", "()Ljava/lang/String;"));
    } else if (scheme && strcmp(scheme, "content") == 0) {
        /* it can be read now, and maybe not later: a copy is kept */
        jobject resolver = ask(env, me(), "getContentResolver", "()Landroid/content/ContentResolver;");
        jobject opened = ask(env, resolver, "openFileDescriptor", "(Landroid/net/Uri;Ljava/lang/String;)Landroid/os/ParcelFileDescriptor;", uri, to_java(env, "r"));
        int from = opened ? ask_int(env, opened, "detachFd", "()I") : 0;
        if (from > 0) {
            char name[256], path[2048];
            name_of(env, resolver, uri, name, sizeof(name));
            snprintf(path, sizeof(path), "%s/received", app.settings);
            mkdir(path, 0700);
            snprintf(path, sizeof(path), "%s/received/%s", app.settings, name);
            if (copy_into(from, path) == 0) out = strdup(path);
            else unlink(path);
            close(from);
        }
    }
    free(scheme);
    (*env)->PopLocalFrame(env, NULL);
    return out;
}

/* ---------- the screen ---------- */

static void draw(void) {
    if (!app.window) return;
    int w = ANativeWindow_getWidth(app.window), h = ANativeWindow_getHeight(app.window);
    if (w <= 0 || h <= 0) return;
    if (w != app.w || h != app.h || !app.pixels) {
        free(app.pixels);
        app.pixels = malloc((size_t)w * (size_t)h * 4);
        app.w = w;
        app.h = h;
        if (!app.pixels) return;
    }
    ARect c = app.content;
    if (c.right > w) c.right = w;
    if (c.bottom > h) c.bottom = h;
    if (c.right - c.left > 100 && c.bottom - c.top > 100) ui_area(c.left, c.top, c.right - c.left, c.bottom - c.top);
    else ui_area(0, 0, w, h);
    ui_draw(app.pixels, w, h);
    ANativeWindow_setBuffersGeometry(app.window, w, h, WINDOW_FORMAT_RGBX_8888);
    ANativeWindow_Buffer to;
    if (ANativeWindow_lock(app.window, &to, NULL) != 0) return;
    for (int y = 0; y < h && y < to.height; y++) {
        const uint32_t *in = app.pixels + (size_t)y * (size_t)w;
        uint32_t *out = (uint32_t *)to.bits + (size_t)y * (size_t)to.stride;
        /* red first in memory here */
        for (int x = 0; x < w && x < to.width; x++) out[x] = 0xFF000000u | (in[x] & 0xFF00u) | in[x] >> 16 | (in[x] & 0xFFu) << 16;
    }
    ANativeWindow_unlockAndPost(app.window);
}

/* After anything happens: what changed is drawn, and while something moves it is called again. */
static void settle(void) {
    if (app.window && ui_dirty()) draw();
    static char said[256]; /* what the window says on top, for tests; never a path */
    if (!ui_busy() && strncmp(said, ui_header(), sizeof(said) - 1) != 0) {
        snprintf(said, sizeof(said), "%s", ui_header());
        LOG("says: %s", said);
    }
    int every = !app.window ? 0 : ui_wait();
    if (every == app.every) return;
    app.every = every;
    struct itimerspec when = {{0, every * 1000000L}, {0, every * 1000000L}};
    timerfd_settime(app.timer, 0, &when, NULL);
}

static int on_time(int fd, int events, void *data) {
    (void)events;
    (void)data;
    uint64_t times;
    if (read(fd, &times, sizeof(times)) == (ssize_t)sizeof(times)) ui_tick();
    settle();
    return 1;
}

static int on_note(int fd, int events, void *data) {
    (void)events;
    (void)data;
    void *note = NULL;
    if (read(fd, &note, sizeof(note)) == (ssize_t)sizeof(note) && note) ui_note(note);
    if (app.waiting && !ui_busy()) {
        ui_open(app.waiting);
        free(app.waiting);
        app.waiting = NULL;
    }
    settle();
    return 1;
}

/* ---------- fingers and keys ---------- */

static int on_touch(const AInputEvent *e) {
    int action = AMotionEvent_getAction(e) & AMOTION_EVENT_ACTION_MASK;
    int x = (int)AMotionEvent_getX(e, 0), y = (int)AMotionEvent_getY(e, 0);
    uint32_t time = (uint32_t)(AMotionEvent_getEventTime(e) / 1000000);
    if (AMotionEvent_getPointerCount(e) > 1 && (action == AMOTION_EVENT_ACTION_POINTER_DOWN || action == AMOTION_EVENT_ACTION_MOVE)) {
        /* two fingers: no tap, and nothing one of them alone does */
        float ax = AMotionEvent_getX(e, 0), ay = AMotionEvent_getY(e, 0), bx = AMotionEvent_getX(e, 1), by = AMotionEvent_getY(e, 1);
        if (action == AMOTION_EVENT_ACTION_POINTER_DOWN) ui_finger(x, y, time, FINGER_LOST);
        ui_pinch((int)((ax + bx) / 2), (int)((ay + by) / 2), __builtin_hypotf(ax - bx, ay - by), action == AMOTION_EVENT_ACTION_POINTER_DOWN);
        return 1;
    }
    switch (action) {
    case AMOTION_EVENT_ACTION_DOWN: ui_finger(x, y, time, FINGER_DOWN); return 1;
    case AMOTION_EVENT_ACTION_MOVE: ui_finger(x, y, time, FINGER_MOVE); return 1;
    case AMOTION_EVENT_ACTION_UP: ui_finger(x, y, time, FINGER_UP); return 1;
    /* one of several is lifted: what is left of them is not a tap */
    case AMOTION_EVENT_ACTION_POINTER_UP:
    case AMOTION_EVENT_ACTION_CANCEL: ui_finger(x, y, time, FINGER_LOST); return 1;
    case AMOTION_EVENT_ACTION_SCROLL: ui_wheel(x, y, AMotionEvent_getAxisValue(e, AMOTION_EVENT_AXIS_VSCROLL, 0) > 0 ? -1 : 1); return 1;
    default: return 0;
    }
}

static int on_key(const AInputEvent *e) {
    static const struct {
        int32_t code;
        int key;
    } keys[] = {{AKEYCODE_DEL, KEY_BACK},         {AKEYCODE_FORWARD_DEL, KEY_DELETE}, {AKEYCODE_ENTER, KEY_ENTER},     {AKEYCODE_NUMPAD_ENTER, KEY_ENTER}, {AKEYCODE_DPAD_CENTER, KEY_ENTER},
                {AKEYCODE_ESCAPE, KEY_ESCAPE},    {AKEYCODE_TAB, KEY_TAB},            {AKEYCODE_DPAD_LEFT, KEY_LEFT}, {AKEYCODE_DPAD_RIGHT, KEY_RIGHT},   {AKEYCODE_DPAD_UP, KEY_UP},
                {AKEYCODE_DPAD_DOWN, KEY_DOWN},   {AKEYCODE_PAGE_UP, KEY_PAGE_UP},    {AKEYCODE_PAGE_DOWN, KEY_PAGE_DOWN}, {AKEYCODE_MOVE_HOME, KEY_HOME}, {AKEYCODE_MOVE_END, KEY_END}};
    int32_t code = AKeyEvent_getKeyCode(e), action = AKeyEvent_getAction(e), meta = AKeyEvent_getMetaState(e);
    if (code == AKEYCODE_BACK) {
        if (action != AKEY_EVENT_ACTION_UP) return 1;
        /* with nowhere to go back to, it leaves; but a repair is not cut short */
        if (!ui_back() && ui_close()) ANativeActivity_finish(app.activity);
        return 1;
    }
    if (action != AKEY_EVENT_ACTION_DOWN) return 0;
    int control = (meta & AMETA_CTRL_ON) != 0, shift = (meta & AMETA_SHIFT_ON) != 0;
    for (size_t i = 0; i < sizeof(keys) / sizeof(keys[0]); i++) {
        if (keys[i].code != code) continue;
        ui_key(keys[i].key, 0, control, shift);
        if (keys[i].key == KEY_ENTER) keyboard(0);
        return 1;
    }
    if (control && code >= AKEYCODE_A && code <= AKEYCODE_Z) {
        ui_key(KEY_LETTER, (char)('a' + code - AKEYCODE_A), 1, shift);
        return 1;
    }
    JNIEnv *env = java();
    if ((*env)->PushLocalFrame(env, 8) != 0) return 0;
    jobject event = make(env, "android/view/KeyEvent", "(JJIIIIII)V", (jlong)0, (jlong)0, action, code, 0, meta, AInputEvent_getDeviceId(e), AKeyEvent_getScanCode(e));
    uint32_t c = (uint32_t)ask_int(env, event, "getUnicodeChar", "()I");
    (*env)->PopLocalFrame(env, NULL);
    if (c < 32 || c > 0x10FFFF) return 0; /* the top bit marks an accent that waits for its letter */
    char utf8[4];
    size_t more = c < 0x80 ? 0 : c < 0x800 ? 1 : c < 0x10000 ? 2 : 3, n = 0;
    static const unsigned char lead[] = {0, 0xC0, 0xE0, 0xF0};
    utf8[n++] = (char)(lead[more] | (c >> (6 * more)));
    while (more--) utf8[n++] = (char)(0x80 | ((c >> (6 * more)) & 0x3F));
    ui_text(utf8, n);
    return 1;
}

static int on_input(int fd, int events, void *data) {
    (void)fd;
    (void)events;
    AInputQueue *queue = data;
    AInputEvent *e = NULL;
    while (app.queue == queue && AInputQueue_getEvent(queue, &e) >= 0) {
        if (AInputQueue_preDispatchEvent(queue, e)) continue; /* the keyboard on the screen takes it first */
        int32_t type = AInputEvent_getType(e);
        int used = type == AINPUT_EVENT_TYPE_MOTION ? on_touch(e) : type == AINPUT_EVENT_TYPE_KEY ? on_key(e) : 0;
        AInputQueue_finishEvent(queue, e, used);
    }
    settle();
    return 1;
}

/* ---------- the system's calls ---------- */

static void on_window(ANativeActivity *a, ANativeWindow *window) {
    if (a != app.activity) return;
    app.window = window;
    draw();
    settle();
    LOG("window %d x %d, drawn", app.w, app.h);
}

static void on_window_changed(ANativeActivity *a, ANativeWindow *window) {
    if (a != app.activity || window != app.window) return;
    draw();
    settle();
}

static void on_window_gone(ANativeActivity *a, ANativeWindow *window) {
    (void)a;
    if (window == app.window) app.window = NULL;
    settle();
}

static void on_queue(ANativeActivity *a, AInputQueue *queue) {
    if (a != app.activity) return;
    app.queue = queue;
    AInputQueue_attachLooper(queue, ALooper_forThread(), ALOOPER_POLL_CALLBACK, on_input, queue);
}

static void on_queue_gone(ANativeActivity *a, AInputQueue *queue) {
    (void)a;
    AInputQueue_detachLooper(queue);
    if (queue == app.queue) app.queue = NULL;
}

static void on_content(ANativeActivity *a, const ARect *content) {
    if (a != app.activity) return;
    app.content = *content;
    draw();
    settle();
}

static void on_resume(ANativeActivity *a) {
    if (a != app.activity) return;
    ui_awake(); /* it may come back from the switch that lets files be read */
    settle();
}

static void on_focus(ANativeActivity *a, int has) {
    if (has) on_resume(a);
}

static void on_destroy(ANativeActivity *a) {
    if (a == app.activity) app.window = NULL, app.queue = NULL;
}

/* ---------- start ---------- */

static int add_first(Face face, const char *const *names) {
    for (; *names; names++) {
        char path[256];
        snprintf(path, sizeof(path), "/system/fonts/%s", *names);
        if (font_add(face, path) == 0) return 0;
    }
    return -1;
}

static void load_fonts(void) {
    static const char *const regular[] = {"Roboto-Regular.ttf", "RobotoStatic-Regular.ttf", "NotoSans-Regular.ttf", "DroidSans.ttf", NULL};
    static const char *const bold[] = {"Roboto-Bold.ttf", "RobotoStatic-Bold.ttf", "SourceSansPro-Bold.ttf", "NotoSans-Bold.ttf", "DroidSans-Bold.ttf", NULL};
    /* with Chinese: the light name is what some versions call the only one they have */
    static const char *const wide[] = {"NotoSansCJK-Regular.ttc", "NotoSansSC-Regular.otf", "NotoSansHans-Regular.otf", "DroidSansFallback.ttf", NULL};
    int found = add_first(FACE_REGULAR, regular);
    add_first(FACE_BOLD, bold);
    int chinese = add_first(FACE_REGULAR, wide);
    LOG("fonts: %s, Chinese: %s", found == 0 ? "yes" : "none", chinese == 0 ? "yes" : "none");
}

static void first_start(ANativeActivity *a) {
    snprintf(app.settings, sizeof(app.settings), "%s", a->internalDataPath);
    char path[2048];
    mkdir(app.settings, 0700);
    snprintf(path, sizeof(path), "%s/tmp", app.settings);
    mkdir(path, 0700);
    /* where the engine keeps its own files: here nothing else says it */
    setenv("TMPDIR", path, 1);
    setenv("HOME", app.settings, 1);
    snprintf(path, sizeof(path), "%s/engine", app.settings);
    setenv("KEBITX_CACHE_DIR", path, 1);
    struct stat st;
    if (stat(SHARED "/games/com.mojang", &st) == 0) setenv("KEBITX_COM_MOJANG", SHARED "/games/com.mojang", 1);

    app.engine = dlopen("libkebitx_ffi.so", RTLD_NOW | RTLD_LOCAL);
    if (!app.engine) LOG("no engine: %s", dlerror());
    load_fonts();
    AConfiguration *config = AConfiguration_new();
    AConfiguration_fromAssetManager(config, a->assetManager);
    char language[3] = "";
    AConfiguration_getLanguage(config, language);
    int density = AConfiguration_getDensity(config);
    AConfiguration_delete(config);
    app.scale = density >= 120 && density <= 1000 ? (float)density / 160 : 2;

    app.timer = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK | TFD_CLOEXEC);
    if (pipe2(app.notes, O_CLOEXEC) != 0 || app.timer < 0) abort();
    ALooper_addFd(ALooper_forThread(), app.notes[0], ALOOPER_POLL_CALLBACK, ALOOPER_EVENT_INPUT, on_note, NULL);
    ALooper_addFd(ALooper_forThread(), app.timer, ALOOPER_POLL_CALLBACK, ALOOPER_EVENT_INPUT, on_time, NULL);
    const System system = {symbol, start, post, list, show, copy, paste, SHARED, app.settings, make_folder, 1, keyboard, access_files, .watch = watch_read};
    int ready = ui_start(&system, language[0] ? language : "en", app.scale);
    LOG("engine %s, language %s, scale %.2f, Android %d", ready == 0 ? "ready" : "missing", language, (double)app.scale, a->sdkVersion);
}

JNIEXPORT void ANativeActivity_onCreate(ANativeActivity *a, void *saved, size_t size) {
    (void)saved;
    (void)size;
    *a->callbacks = (ANativeActivityCallbacks){
        .onResume = on_resume,
        .onDestroy = on_destroy,
        .onWindowFocusChanged = on_focus,
        .onNativeWindowCreated = on_window,
        .onNativeWindowResized = on_window_changed,
        .onNativeWindowRedrawNeeded = on_window_changed,
        .onNativeWindowDestroyed = on_window_gone,
        .onInputQueueCreated = on_queue,
        .onInputQueueDestroyed = on_queue_gone,
        .onContentRectChanged = on_content,
    };
    /* opening a file from another app makes a new one, in the same program */
    ANativeActivity *before = app.window || app.queue ? app.activity : NULL;
    app.activity = a;
    app.window = NULL;
    app.queue = NULL;
    app.content = (ARect){0, 0, 0, 0};
    if (before) ANativeActivity_finish(before);
    int first = !app.started;
    if (first) {
        app.started = 1;
        first_start(a);
    }
    char *path = asked_to_open();
    if (path && ui_busy()) {
        free(app.waiting);
        app.waiting = path;
        return;
    }
    if (path || first) ui_open(path);
    free(path);
}
