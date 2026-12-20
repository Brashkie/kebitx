/* kebitx's desktop app on Windows, in C on Win32 alone. The window itself is ui.c, the same as on
 * every system: this puts its picture on the screen, passes on what people do, and has what is only
 * Windows': its file dialogs, things dropped from Explorer, and what a screen reader asks.
 *
 *   kebitx-app.exe [path]
 *
 * For tests, with no one at the screen:
 *
 *   kebitx-app.exe [path] --steps sp --capture out.bmp
 *
 * opens path, or the list of places without one, runs the steps in order (s: select the first row,
 * p: preview the repair, a: apply it, without asking, u: undo it, k: package it to the file
 * `--package-to` names, w: read the world, c: convert it, without asking, from the first world it can
 * start from, m: compare it with the folder `--package-to` names, b: build it into the first of its
 * targets, without asking, g: list its models and textures, n: the next row, 2: its image), saves the window and exits. `--theme dark|light` and `--lang es` override
 * what the settings say, and a test leaves no settings or recent items. */
#define WIN32_LEAN_AND_MEAN
#define UNICODE
#define _UNICODE
#define COBJMACROS
#include <windows.h>
#include <dwmapi.h>
#include <imm.h>
#include <objbase.h>
#include <oleacc.h>
#include <shellapi.h>
#include <shlobj.h>
#include <shobjidl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

#include "draw.h"
#include "ui.h"
#include "watch.h"
#ifdef ENGINE_INSIDE
#include "inside.h"
#endif

enum { WM_APP_NOTE = WM_APP + 1, TIMER_TICK = 1 };
#define PATH_MOST 32768
#define PARTS_MOST 256

static struct {
    HWND window;
    HMODULE engine;
    HDC picture; /* where the window is drawn, as large as it is */
    HBITMAP bitmap;
    HGDIOBJ before;
    uint32_t *pixels;
    int w, h;
    int ticking, tracking, wheel;
    WCHAR high; /* the first half of a character that comes in two */
    char *steps, *with, *capture_to;
    int focus_said;
    UINT header_said;
} app;

/* ---------- text: UTF-8 inside, UTF-16 for Windows ---------- */

static WCHAR *wide(const char *utf8) {
    int n = utf8 ? MultiByteToWideChar(CP_UTF8, 0, utf8, -1, NULL, 0) : 0;
    WCHAR *out = n > 0 ? malloc((size_t)n * sizeof(WCHAR)) : NULL;
    if (out) MultiByteToWideChar(CP_UTF8, 0, utf8, -1, out, n);
    return out;
}

static char *narrow(const WCHAR *text) {
    int n = text ? WideCharToMultiByte(CP_UTF8, 0, text, -1, NULL, 0, NULL, NULL) : 0;
    char *out = n > 0 ? malloc((size_t)n) : NULL;
    if (out) WideCharToMultiByte(CP_UTF8, 0, text, -1, out, n, NULL, NULL);
    return out;
}

/* Into memory that is there; 0 if it fits. */
static int narrow_into(const WCHAR *text, char *out, size_t room) { return WideCharToMultiByte(CP_UTF8, 0, text, -1, out, (int)room, NULL, NULL) > 0 ? 0 : -1; }

/* ---------- what the window asks of the system ---------- */

#ifdef ENGINE_INSIDE
static int load_engine(void) { return 0; }
static void *symbol(const char *name) { return inside_symbol(name); }
#else
static int load_engine(void) {
    static WCHAR path[PATH_MOST];
    DWORD n = GetModuleFileNameW(NULL, path, PATH_MOST);
    if (n == 0 || n >= PATH_MOST) return -1;
    WCHAR *slash = wcsrchr(path, L'\\');
    if (!slash || (size_t)(slash - path) + 16 >= PATH_MOST) return -1;
    wcscpy(slash + 1, L"kebitx_ffi.dll");
    app.engine = LoadLibraryExW(path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH);
    return app.engine ? 0 : -1;
}
static void *symbol(const char *name) { return app.engine ? (void *)GetProcAddress(app.engine, name) : NULL; }
#endif

typedef struct {
    void (*work)(void *);
    void *arg;
} Work;

static DWORD WINAPI run(void *arg) {
    Work w = *(Work *)arg;
    free(arg);
    w.work(w.arg);
    return 0;
}

static int start(void (*work)(void *), void *arg) {
    Work *w = malloc(sizeof(*w));
    if (!w) return -1;
    *w = (Work){work, arg};
    HANDLE thread = CreateThread(NULL, 0, run, w, 0, NULL);
    if (!thread) {
        free(w);
        return -1;
    }
    CloseHandle(thread);
    return 0;
}

static void post(void *note) { PostMessageW(app.window, WM_APP_NOTE, 0, (LPARAM)note); }

static int list(const char *folder, void (*each)(void *, const char *, int), void *to) {
    WCHAR *path = wide(folder);
    size_t n = path ? wcslen(path) : 0;
    WCHAR *pattern = path ? malloc((n + 3) * sizeof(WCHAR)) : NULL;
    int ok = -1;
    if (pattern) {
        wcscpy(pattern, path);
        wcscpy(pattern + n, n && (path[n - 1] == L'\\' || path[n - 1] == L'/') ? L"*" : L"\\*");
        WIN32_FIND_DATAW found;
        HANDLE h = FindFirstFileW(pattern, &found);
        if (h != INVALID_HANDLE_VALUE) {
            ok = 0;
            do {
                char name[MAX_PATH * 3 + 1];
                if (each && wcscmp(found.cFileName, L".") != 0 && wcscmp(found.cFileName, L"..") != 0 && narrow_into(found.cFileName, name, sizeof(name)) == 0)
                    each(to, name, (found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0);
            } while (FindNextFileW(h, &found));
            FindClose(h);
        }
    }
    free(pattern);
    free(path);
    return ok;
}

/* The folder in Explorer, or the file chosen inside its folder. */
static void show(const char *folder) {
    WCHAR *path = wide(folder);
    DWORD kind = path ? GetFileAttributesW(path) : INVALID_FILE_ATTRIBUTES;
    if (kind != INVALID_FILE_ATTRIBUTES && (kind & FILE_ATTRIBUTE_DIRECTORY)) {
        ShellExecuteW(app.window, L"open", path, NULL, NULL, SW_SHOWNORMAL);
    } else if (kind != INVALID_FILE_ATTRIBUTES) {
        size_t size = wcslen(path) + 16;
        WCHAR *args = malloc(size * sizeof(WCHAR));
        if (args) {
            _snwprintf(args, size, L"/select,\"%s\"", path);
            args[size - 1] = L'\0';
            ShellExecuteW(app.window, L"open", L"explorer.exe", args, NULL, SW_SHOWNORMAL);
            free(args);
        }
    }
    free(path);
}

/* Windows ends its lines with two characters. */
static void copy(const char *text) {
    size_t lines = 0;
    for (const char *p = text; *p; p++) lines += *p == '\n';
    char *full = malloc(strlen(text) + lines + 1), *to = full;
    if (!full) return;
    for (const char *p = text; *p; p++) {
        if (*p == '\n' && (p == text || p[-1] != '\r')) *to++ = '\r';
        *to++ = *p;
    }
    *to = '\0';
    WCHAR *out = wide(full);
    free(full);
    size_t bytes = out ? (wcslen(out) + 1) * sizeof(WCHAR) : 0;
    HGLOBAL memory = bytes ? GlobalAlloc(GMEM_MOVEABLE, bytes) : NULL;
    void *place = memory ? GlobalLock(memory) : NULL;
    if (place) {
        memcpy(place, out, bytes);
        GlobalUnlock(memory);
    }
    free(out);
    if (place && OpenClipboard(app.window)) {
        EmptyClipboard();
        if (SetClipboardData(CF_UNICODETEXT, memory)) memory = NULL; /* it is the clipboard's from here */
        CloseClipboard();
    }
    if (memory) GlobalFree(memory);
}

static void paste(void) {
    if (!OpenClipboard(app.window)) return;
    HANDLE memory = GetClipboardData(CF_UNICODETEXT);
    const WCHAR *text = memory ? GlobalLock(memory) : NULL;
    char *utf8 = narrow(text);
    if (text) GlobalUnlock(memory);
    CloseClipboard();
    if (utf8) ui_text(utf8, strlen(utf8));
    free(utf8);
}

static int make_folder(const char *folder) {
    WCHAR *path = wide(folder);
    int ok = path && (CreateDirectoryW(path, NULL) || GetLastError() == ERROR_ALREADY_EXISTS);
    free(path);
    return ok ? 0 : -1;
}

static int is_dark(void) {
    DWORD light = 1, size = sizeof(light);
    LSTATUS got = RegGetValueW(HKEY_CURRENT_USER, L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", L"AppsUseLightTheme", RRF_RT_REG_DWORD, NULL, &light, &size);
    return got == ERROR_SUCCESS && light == 0;
}

static int whole(const char *path, char *out, size_t room) {
    static WCHAR full[PATH_MOST];
    WCHAR *given = wide(path);
    DWORD n = given ? GetFullPathNameW(given, PATH_MOST, full, NULL) : 0;
    free(given);
    return n && n < PATH_MOST ? narrow_into(full, out, room) : -1;
}

/* The system's file dialogs. Their GUIDs here: asking for them by name would bring in a library just
 * for these constants. */
static const CLSID open_dialog = {0xDC1C5A9C, 0xE88A, 0x4DDE, {0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7}};
static const CLSID save_dialog = {0xC0B4E2F3, 0xBA21, 0x4773, {0x8D, 0xBA, 0x33, 0x5E, 0xC9, 0x46, 0xEB, 0x8B}};
static const IID dialog_iface = {0x42F85136, 0xDB7E, 0x439C, {0x85, 0xF1, 0xE4, 0x07, 0x5D, 0x13, 0x5F, 0xC8}};
static const IID shell_item_iface = {0x43826D1E, 0xE718, 0x42EE, {0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE}};
/* so each dialog remembers where it was last, apart from the others */
static const GUID folder_memory = {0x6B7E2C10, 0x4F3A, 0x4E21, {0x9C, 0x1D, 0x2A, 0x51, 0x7E, 0x90, 0x11, 0xA1}};
static const GUID file_memory = {0x6B7E2C11, 0x4F3A, 0x4E21, {0x9C, 0x1D, 0x2A, 0x51, 0x7E, 0x90, 0x11, 0xA2}};

static int pick(PickKind what, const char *title, const char *accept, const char *name, const char *extension, const char *const places[2], char *out, size_t room) {
    IFileDialog *dialog = NULL;
    if (app.capture_to) return 0;
    if (FAILED(CoCreateInstance(what == PICK_SAVE ? &save_dialog : &open_dialog, NULL, CLSCTX_INPROC_SERVER, &dialog_iface, (void **)&dialog))) return -1;
    FILEOPENDIALOGOPTIONS options = 0;
    IFileDialog_GetOptions(dialog, &options);
    options |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | (what == PICK_FOLDER ? FOS_PICKFOLDERS : what == PICK_FILE ? FOS_FILEMUSTEXIST : FOS_OVERWRITEPROMPT);
    IFileDialog_SetOptions(dialog, options);
    WCHAR *words = wide(title), *button = wide(accept);
    if (words) IFileDialog_SetTitle(dialog, words);
    if (what == PICK_SAVE) {
        int world = strcmp(extension, "mcworld") == 0, addon = strcmp(extension, "mcaddon") == 0;
        WCHAR *kind = wide(ui_tr(world ? "Minecraft world (*.mcworld)" : addon ? "A file with everything (.mcaddon)" : "Minecraft pack (*.mcpack)")), *ending = wide(extension), *called = wide(name), pattern[32];
        _snwprintf(pattern, 32, L"*.%s", ending ? ending : L"*");
        pattern[31] = L'\0';
        COMDLG_FILTERSPEC type = {kind ? kind : pattern, pattern};
        IFileDialog_SetFileTypes(dialog, 1, &type);
        if (ending) IFileDialog_SetDefaultExtension(dialog, ending);
        if (called) IFileDialog_SetFileName(dialog, called);
        free(kind);
        free(ending);
        free(called);
    } else {
        IFileDialog_SetClientGuid(dialog, what == PICK_FOLDER ? &folder_memory : &file_memory);
        if (button) IFileDialog_SetOkButtonLabel(dialog, button);
        if (what == PICK_FILE) {
            WCHAR *mods = wide(ui_tr("Mods and packs (*.jar, *.zip)")), *all = wide(ui_tr("All files"));
            COMDLG_FILTERSPEC types[] = {{mods ? mods : L"*.jar", L"*.jar;*.zip;*.mcpack;*.mcaddon;*.mcworld;*.mctemplate"}, {all ? all : L"*.*", L"*.*"}};
            IFileDialog_SetFileTypes(dialog, 2, types);
            free(mods);
            free(all);
        }
        /* the game's folders in the side bar, and the first of them to start from, until the dialog
           has somewhere of its own to remember */
        for (int i = 0; i < 2 && places && places[i]; i++) {
            IShellItem *where = NULL;
            WCHAR *folder = wide(places[i]);
            if (folder && SUCCEEDED(SHCreateItemFromParsingName(folder, NULL, &shell_item_iface, (void **)&where))) {
                IFileDialog_AddPlace(dialog, where, FDAP_TOP);
                if (i == 0) IFileDialog_SetDefaultFolder(dialog, where);
                IShellItem_Release(where);
            }
            free(folder);
        }
    }
    free(words);
    free(button);
    int picked = 0;
    IShellItem *item = NULL;
    if (SUCCEEDED(IFileDialog_Show(dialog, app.window)) && SUCCEEDED(IFileDialog_GetResult(dialog, &item))) {
        WCHAR *path = NULL;
        if (SUCCEEDED(IShellItem_GetDisplayName(item, SIGDN_FILESYSPATH, &path))) {
            picked = narrow_into(path, out, room) == 0;
            CoTaskMemFree(path);
        }
        IShellItem_Release(item);
    }
    IFileDialog_Release(dialog);
    return picked;
}

/* ---------- fonts: the system's, mapped and not read whole ---------- */

static int add_font(Face face, const WCHAR *name) {
    WCHAR path[MAX_PATH + 64];
    UINT n = GetWindowsDirectoryW(path, MAX_PATH);
    if (!n || n >= MAX_PATH) return -1;
    _snwprintf(path + n, 64, L"\\Fonts\\%s", name);
    path[MAX_PATH + 63] = L'\0';
    HANDLE file = CreateFileW(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    if (file == INVALID_HANDLE_VALUE) return -1;
    LARGE_INTEGER size;
    HANDLE map = GetFileSizeEx(file, &size) ? CreateFileMappingW(file, NULL, PAGE_READONLY, 0, 0, NULL) : NULL;
    CloseHandle(file);
    const void *data = map ? MapViewOfFile(map, FILE_MAP_READ, 0, 0, 0) : NULL;
    if (map) CloseHandle(map); /* the view keeps it */
    if (!data) return -1;
    if (font_add_memory(face, data, (size_t)size.QuadPart) == 0) return 0;
    UnmapViewOfFile(data);
    return -1;
}

/* A name in Chinese, Korean or Japanese, or a symbol: these are only opened then. */
static int more_fonts(void) {
    static const WCHAR *const names[] = {L"msyh.ttc", L"malgun.ttf", L"YuGothM.ttc", L"seguisym.ttf", L"arial.ttf"};
    int added = 0;
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) added |= add_font(FACE_REGULAR, names[i]) == 0;
    add_font(FACE_BOLD, L"msyhbd.ttc");
    add_font(FACE_BOLD, L"malgunbd.ttf");
    return added;
}

static int load_fonts(void) {
    static const WCHAR *const names[][2] = {{L"segoeui.ttf", L"segoeuib.ttf"}, {L"tahoma.ttf", L"tahomabd.ttf"}, {L"arial.ttf", L"arialbd.ttf"}};
    font_on_missing(more_fonts);
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
        if (add_font(FACE_REGULAR, names[i][0]) != 0) continue;
        add_font(FACE_BOLD, names[i][1]);
        return 0;
    }
    return -1;
}

/* ---------- the picture ---------- */

static void drop_picture(void) {
    if (!app.picture) return;
    SelectObject(app.picture, app.before);
    DeleteObject(app.bitmap);
    DeleteDC(app.picture);
    app.picture = NULL;
}

/* Draws the window, if something in it changed; -1 if it cannot. */
static int draw(int w, int h) {
    if (w <= 0 || h <= 0) return -1;
    if (!app.picture || w != app.w || h != app.h) {
        drop_picture();
        BITMAPINFO info = {.bmiHeader = {sizeof(BITMAPINFOHEADER), w, -h, 1, 32, BI_RGB}};
        void *pixels = NULL;
        app.picture = CreateCompatibleDC(NULL);
        app.bitmap = app.picture ? CreateDIBSection(app.picture, &info, DIB_RGB_COLORS, &pixels, NULL, 0) : NULL;
        if (!app.bitmap) {
            if (app.picture) DeleteDC(app.picture);
            app.picture = NULL;
            return -1;
        }
        app.before = SelectObject(app.picture, app.bitmap);
        app.pixels = pixels;
        app.w = w;
        app.h = h;
    } else if (!ui_dirty()) {
        return 0;
    }
    GdiFlush();
    ui_draw(app.pixels, w, h);
    return 0;
}

static int save_capture(const char *to) {
    RECT area;
    GetClientRect(app.window, &area);
    if (draw(area.right, area.bottom) != 0) return -1;
    size_t count = (size_t)app.w * (size_t)app.h, i = 1;
    while (i < count && app.pixels[i] == app.pixels[0]) i++;
    if (i == count) return -1; /* one colour everywhere: nothing was drawn */
    WCHAR *path = wide(to);
    FILE *f = path ? _wfopen(path, L"wb") : NULL;
    free(path);
    if (!f) return -1;
    DWORD size = (DWORD)(count * 4);
    BITMAPFILEHEADER head = {.bfType = 0x4D42, .bfOffBits = sizeof(BITMAPFILEHEADER) + sizeof(BITMAPINFOHEADER)};
    BITMAPINFOHEADER info = {sizeof(info), app.w, -app.h, 1, 32, BI_RGB};
    head.bfSize = head.bfOffBits + size;
    int ok = fwrite(&head, sizeof(head), 1, f) == 1 && fwrite(&info, sizeof(info), 1, f) == 1 && fwrite(app.pixels, size, 1, f) == 1;
    return fclose(f) == 0 && ok ? 0 : -1;
}

/* Tests: the next step, or the capture when there are none left. */
static void next_step(void) {
    if (!app.capture_to) return;
    while (!ui_busy() && app.steps && *app.steps) {
        RECT area;
        GetClientRect(app.window, &area);
        draw(area.right, area.bottom);
        ui_step(*app.steps++, app.with);
    }
    if (!ui_busy()) PostQuitMessage(save_capture(app.capture_to) == 0 ? 0 : 3);
}

/* The frame around it, of its colours. */
static void paint_frame(void) {
    static int dark = -1;
    static uint32_t edge;
    if (dark == ui_is_dark() && edge == ui_edge_color()) return;
    dark = ui_is_dark();
    edge = ui_edge_color();
    BOOL on = dark;
    COLORREF caption = RGB(edge >> 16 & 255, edge >> 8 & 255, edge & 255);
    DwmSetWindowAttribute(app.window, 20 /* DWMWA_USE_IMMERSIVE_DARK_MODE */, &on, sizeof(on));
    DwmSetWindowAttribute(app.window, 35 /* DWMWA_CAPTION_COLOR, Windows 11 */, &caption, sizeof(caption));
}

/* ---------- what a screen reader asks ---------- */

/* The window as one object, whose children are the parts ui.c tells of. It lives as long as the app:
 * nobody has to count who holds it. */
static UiPart parts[PARTS_MOST];

static const UiPart *part_of(const VARIANT *who) {
    int n = ui_parts(parts, PARTS_MOST);
    return who->vt == VT_I4 && who->lVal >= 1 && who->lVal <= n ? &parts[who->lVal - 1] : NULL;
}

static HRESULT say(const char *text, BSTR *out) {
    *out = NULL;
    WCHAR *w = text && *text ? wide(text) : NULL;
    if (!w) return S_FALSE;
    *out = SysAllocString(w);
    free(w);
    return *out ? S_OK : E_OUTOFMEMORY;
}

static HRESULT STDMETHODCALLTYPE acc_query(IAccessible *me, REFIID iid, void **out) {
    static const IID unknown = {0, 0, 0, {0xC0, 0, 0, 0, 0, 0, 0, 0x46}}, dispatch = {0x20400, 0, 0, {0xC0, 0, 0, 0, 0, 0, 0, 0x46}};
    static const IID accessible = {0x618736E0, 0x3C3D, 0x11CF, {0x81, 0x0C, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71}};
    int mine = memcmp(iid, &unknown, sizeof(IID)) == 0 || memcmp(iid, &dispatch, sizeof(IID)) == 0 || memcmp(iid, &accessible, sizeof(IID)) == 0;
    *out = mine ? me : NULL;
    return mine ? S_OK : E_NOINTERFACE;
}
static ULONG STDMETHODCALLTYPE acc_hold(IAccessible *me) { return (void)me, 2; }
static ULONG STDMETHODCALLTYPE acc_release(IAccessible *me) { return (void)me, 1; }
static HRESULT STDMETHODCALLTYPE acc_types(IAccessible *me, UINT *n) { return (void)me, *n = 0, S_OK; }
static HRESULT STDMETHODCALLTYPE acc_type(IAccessible *me, UINT i, LCID l, ITypeInfo **t) { return (void)me, (void)i, (void)l, *t = NULL, E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE acc_names(IAccessible *me, REFIID r, LPOLESTR *s, UINT n, LCID l, DISPID *d) { return (void)me, (void)r, (void)s, (void)n, (void)l, (void)d, E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE acc_invoke(IAccessible *me, DISPID d, REFIID r, LCID l, WORD f, DISPPARAMS *p, VARIANT *v, EXCEPINFO *e, UINT *a) {
    return (void)me, (void)d, (void)r, (void)l, (void)f, (void)p, (void)v, (void)e, (void)a, E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE acc_parent(IAccessible *me, IDispatch **out) {
    (void)me;
    static const IID dispatch = {0x20400, 0, 0, {0xC0, 0, 0, 0, 0, 0, 0, 0x46}};
    return AccessibleObjectFromWindow(app.window, (DWORD)OBJID_WINDOW, &dispatch, (void **)out);
}
static HRESULT STDMETHODCALLTYPE acc_count(IAccessible *me, long *n) { return (void)me, *n = ui_parts(parts, PARTS_MOST), S_OK; }
static HRESULT STDMETHODCALLTYPE acc_child(IAccessible *me, VARIANT who, IDispatch **out) { return (void)me, (void)who, *out = NULL, S_FALSE; }

static HRESULT STDMETHODCALLTYPE acc_name(IAccessible *me, VARIANT who, BSTR *out) {
    (void)me;
    if (who.vt == VT_I4 && who.lVal == CHILDID_SELF) return say("Kebitx", out);
    const UiPart *p = part_of(&who);
    return p ? say(p->name, out) : (*out = NULL, E_INVALIDARG);
}
static HRESULT STDMETHODCALLTYPE acc_value(IAccessible *me, VARIANT who, BSTR *out) {
    (void)me;
    const UiPart *p = part_of(&who);
    return p && p->kind != PART_BUTTON ? say(p->more, out) : (*out = NULL, S_FALSE);
}
static HRESULT STDMETHODCALLTYPE acc_about(IAccessible *me, VARIANT who, BSTR *out) {
    (void)me;
    const UiPart *p = part_of(&who);
    return p && p->kind == PART_BUTTON ? say(p->more, out) : (*out = NULL, S_FALSE);
}
static HRESULT STDMETHODCALLTYPE acc_role(IAccessible *me, VARIANT who, VARIANT *out) {
    (void)me;
    static const long roles[] = {ROLE_SYSTEM_STATICTEXT, ROLE_SYSTEM_PUSHBUTTON, ROLE_SYSTEM_TEXT, ROLE_SYSTEM_LISTITEM, ROLE_SYSTEM_LISTITEM, ROLE_SYSTEM_PUSHBUTTON};
    const UiPart *p = part_of(&who);
    out->vt = VT_I4;
    out->lVal = p ? roles[p->kind] : ROLE_SYSTEM_CLIENT;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE acc_state(IAccessible *me, VARIANT who, VARIANT *out) {
    (void)me;
    const UiPart *p = part_of(&who);
    out->vt = VT_I4;
    out->lVal = !p ? (ui_busy() ? STATE_SYSTEM_BUSY : 0) | STATE_SYSTEM_FOCUSABLE
                   : (p->off ? STATE_SYSTEM_UNAVAILABLE : 0) | (p->chosen ? (p->kind == PART_BUTTON ? STATE_SYSTEM_PRESSED : STATE_SYSTEM_SELECTED) : 0) | (p->focused ? STATE_SYSTEM_FOCUSED : 0) |
                         (p->kind == PART_TEXT ? STATE_SYSTEM_READONLY : STATE_SYSTEM_FOCUSABLE) | (p->kind == PART_ROW || p->kind == PART_CHOICE ? STATE_SYSTEM_SELECTABLE : 0);
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE acc_help(IAccessible *me, VARIANT who, BSTR *out) { return (void)me, (void)who, *out = NULL, S_FALSE; }
static HRESULT STDMETHODCALLTYPE acc_topic(IAccessible *me, BSTR *file, VARIANT who, long *topic) { return (void)me, (void)who, *file = NULL, *topic = 0, S_FALSE; }

static HRESULT STDMETHODCALLTYPE acc_focus(IAccessible *me, VARIANT *out) {
    (void)me;
    int n = ui_parts(parts, PARTS_MOST);
    out->vt = VT_I4;
    out->lVal = CHILDID_SELF;
    for (int i = 0; i < n; i++)
        if (parts[i].focused) out->lVal = i + 1;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE acc_selection(IAccessible *me, VARIANT *out) {
    (void)me;
    int n = ui_parts(parts, PARTS_MOST);
    out->vt = VT_EMPTY;
    for (int i = 0; i < n; i++)
        if (parts[i].chosen && parts[i].kind != PART_BUTTON) out->vt = VT_I4, out->lVal = i + 1;
    return out->vt == VT_EMPTY ? S_FALSE : S_OK;
}
static HRESULT STDMETHODCALLTYPE acc_action(IAccessible *me, VARIANT who, BSTR *out) {
    (void)me;
    const UiPart *p = part_of(&who);
    return p && p->kind != PART_TEXT ? say(ui_tr("Choose"), out) : (*out = NULL, S_FALSE);
}
static HRESULT STDMETHODCALLTYPE acc_select(IAccessible *me, long how, VARIANT who) {
    (void)me;
    const UiPart *p = part_of(&who);
    if (!p || !(how & SELFLAG_TAKEFOCUS) || p->kind != PART_EDIT) return S_FALSE;
    ui_part_use(p->kind, p->id);
    InvalidateRect(app.window, NULL, FALSE);
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE acc_place(IAccessible *me, long *x, long *y, long *w, long *h, VARIANT who) {
    (void)me;
    const UiPart *p = part_of(&who);
    POINT at = {p ? p->x : 0, p ? p->y : 0};
    ClientToScreen(app.window, &at);
    *x = at.x, *y = at.y, *w = p ? p->w : app.w, *h = p ? p->h : app.h;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE acc_go(IAccessible *me, long how, VARIANT from, VARIANT *out) {
    (void)me;
    int n = ui_parts(parts, PARTS_MOST), at = from.vt == VT_I4 ? (int)from.lVal : 0;
    if (how == NAVDIR_FIRSTCHILD) at = 1;
    else if (how == NAVDIR_LASTCHILD) at = n;
    else if (at && (how == NAVDIR_NEXT || how == NAVDIR_DOWN)) at++;
    else if (at && (how == NAVDIR_PREVIOUS || how == NAVDIR_UP)) at--;
    else at = 0;
    out->vt = at >= 1 && at <= n ? VT_I4 : VT_EMPTY;
    out->lVal = at;
    return out->vt == VT_EMPTY ? S_FALSE : S_OK;
}
static HRESULT STDMETHODCALLTYPE acc_hit(IAccessible *me, long x, long y, VARIANT *out) {
    (void)me;
    POINT at = {x, y};
    ScreenToClient(app.window, &at);
    int n = ui_parts(parts, PARTS_MOST);
    out->vt = VT_I4;
    out->lVal = CHILDID_SELF;
    for (int i = 0; i < n; i++)
        if (at.x >= parts[i].x && at.y >= parts[i].y && at.x < parts[i].x + parts[i].w && at.y < parts[i].y + parts[i].h) out->lVal = i + 1;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE acc_use(IAccessible *me, VARIANT who) {
    (void)me;
    const UiPart *p = part_of(&who);
    if (!p || p->off) return E_INVALIDARG;
    /* later: it may open a dialog, and who asked is waiting */
    PostMessageW(app.window, WM_APP_NOTE, (WPARAM)(p->kind + 1), (LPARAM)p->id);
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE acc_rename(IAccessible *me, VARIANT who, BSTR text) { return (void)me, (void)who, (void)text, E_NOTIMPL; }

static HRESULT STDMETHODCALLTYPE acc_shortcut(IAccessible *me, VARIANT who, BSTR *out) { return (void)me, (void)who, *out = NULL, S_FALSE; }

static IAccessibleVtbl acc_table = {acc_query, acc_hold, acc_release, acc_types, acc_type, acc_names, acc_invoke, acc_parent, acc_count, acc_child, acc_name, acc_value, acc_about, acc_role,
                                    acc_state, acc_help, acc_topic, acc_shortcut, acc_focus, acc_selection, acc_action, acc_select, acc_place, acc_go, acc_hit, acc_use, acc_rename, acc_rename};
static IAccessible acc = {&acc_table};

/* Says what the keyboard is on now, and what the window says on top. */
static void tell_readers(void) {
    int n = ui_parts(parts, PARTS_MOST), focus = 0;
    UINT sum = 0;
    for (int i = 0; i < n; i++) {
        if (!parts[i].focused) continue;
        focus = i + 1;
        sum = (UINT)parts[i].kind * 4096 + (UINT)parts[i].id;
    }
    if (focus && (int)sum != app.focus_said) NotifyWinEvent(EVENT_OBJECT_FOCUS, app.window, OBJID_CLIENT, focus);
    app.focus_said = focus ? (int)sum : -1;
    UINT header = 5381;
    for (const char *p = ui_header(); *p; p++) header = header * 33 + (unsigned char)*p;
    if (header != app.header_said && n) NotifyWinEvent(EVENT_OBJECT_NAMECHANGE, app.window, OBJID_CLIENT, 1), NotifyWinEvent(EVENT_SYSTEM_ALERT, app.window, OBJID_CLIENT, 1);
    app.header_said = header;
}

/* ---------- what people do ---------- */

/* After anything that may have changed something. */
static void settle(void) {
    if (ui_closing()) {
        DestroyWindow(app.window);
        return;
    }
    int wait = ui_wait();
    if (wait != app.ticking) {
        BOOL moves = TRUE;
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &moves, 0);
        /* what someone plays moves for who wants the window still too */
        if (wait && (moves || !ui_busy()) && !app.capture_to) SetTimer(app.window, TIMER_TICK, (UINT)wait, NULL);
        else KillTimer(app.window, TIMER_TICK);
        app.ticking = wait;
    }
    if (!ui_dirty()) return;
    paint_frame();
    InvalidateRect(app.window, NULL, FALSE);
}

static int is_down(int key) { return (GetKeyState(key) & 0x8000) != 0; }

/* Returns whether the key is the window's. */
static int on_key(WPARAM w) {
    static const struct {
        WPARAM code;
        int key;
    } keys[] = {{VK_BACK, KEY_BACK}, {VK_TAB, KEY_TAB}, {VK_RETURN, KEY_ENTER}, {VK_ESCAPE, KEY_ESCAPE}, {VK_HOME, KEY_HOME}, {VK_LEFT, KEY_LEFT}, {VK_UP, KEY_UP}, {VK_RIGHT, KEY_RIGHT},
                {VK_DOWN, KEY_DOWN}, {VK_PRIOR, KEY_PAGE_UP}, {VK_NEXT, KEY_PAGE_DOWN}, {VK_END, KEY_END}, {VK_F5, KEY_F5}, {VK_DELETE, KEY_DELETE}};
    int control = is_down(VK_CONTROL), shift = is_down(VK_SHIFT), alt = is_down(VK_MENU);
    if (alt) {
        if (w != VK_HOME) return 0;
        ui_key(KEY_FRONT, 0, 0, 0);
        return 1;
    }
    if (w == VK_INSERT && shift) {
        paste();
        return 1;
    }
    for (size_t i = 0; i < sizeof(keys) / sizeof(keys[0]); i++) {
        if (keys[i].code != w) continue;
        ui_key(keys[i].key, 0, control, shift);
        return 1;
    }
    if (!control || w < 'A' || w > 'Z') return 0;
    ui_key(KEY_LETTER, (char)(w - 'A' + 'a'), 1, shift);
    return 1;
}

static void on_character(WCHAR c) {
    WCHAR both[2] = {app.high, c};
    char utf8[8];
    if (c >= 0xD800 && c < 0xDC00) {
        app.high = c;
        return;
    }
    int pair = c >= 0xDC00 && c < 0xE000;
    app.high = 0;
    if (c < 32 || c == 127 || (pair && !both[0])) return;
    int n = WideCharToMultiByte(CP_UTF8, 0, pair ? both : &c, pair ? 2 : 1, utf8, sizeof(utf8), NULL, NULL);
    if (n > 0) ui_text(utf8, (size_t)n);
}

/* What is written in Chinese, Japanese or Korean is put together by the box it goes in. */
static void place_writing(void) {
    int n = ui_parts(parts, PARTS_MOST);
    HIMC context = ImmGetContext(app.window);
    for (int i = 0; context && i < n; i++) {
        if (parts[i].kind != PART_EDIT || !parts[i].focused) continue;
        COMPOSITIONFORM form = {.dwStyle = CFS_POINT, .ptCurrentPos = {parts[i].x + parts[i].h, parts[i].y + parts[i].h / 4}};
        ImmSetCompositionWindow(context, &form);
    }
    if (context) ImmReleaseContext(app.window, context);
}

static LRESULT CALLBACK on_message(HWND window, UINT message, WPARAM w, LPARAM l) {
    int x = (short)LOWORD(l), y = (short)HIWORD(l);
    switch (message) {
    case WM_ERASEBKGND: return 1; /* WM_PAINT covers everything */
    case WM_PAINT: {
        PAINTSTRUCT ps;
        RECT area;
        HDC dc = BeginPaint(window, &ps);
        GetClientRect(window, &area);
        if (draw(area.right, area.bottom) == 0) BitBlt(dc, 0, 0, app.w, app.h, app.picture, 0, 0, SRCCOPY);
        EndPaint(window, &ps);
        tell_readers();
        return 0;
    }
    case WM_SIZE: InvalidateRect(window, NULL, FALSE); return 0;
    case WM_GETMINMAXINFO: {
        UINT dpi = GetDpiForWindow(window);
        ((MINMAXINFO *)l)->ptMinTrackSize = (POINT){MulDiv(420, (int)dpi, 96), MulDiv(560, (int)dpi, 96)};
        return 0;
    }
    case WM_DPICHANGED: {
        const RECT *r = (const RECT *)l;
        ui_scale((float)HIWORD(w) / 96);
        SetWindowPos(window, NULL, r->left, r->top, r->right - r->left, r->bottom - r->top, SWP_NOZORDER | SWP_NOACTIVATE);
        break;
    }
    case WM_SETTINGCHANGE:
        if (!l || wcscmp((const WCHAR *)l, L"ImmersiveColorSet") != 0) return 0;
        ui_awake();
        break;
    case WM_SETCURSOR:
        if (LOWORD(l) != HTCLIENT) return DefWindowProcW(window, message, w, l);
        SetCursor(LoadCursorW(NULL, ui_cursor() == CURSOR_MOVE ? IDC_SIZEALL : ui_cursor() == CURSOR_TEXT ? IDC_IBEAM : ui_cursor() == CURSOR_HAND ? IDC_HAND : ui_busy() ? IDC_APPSTARTING : IDC_ARROW));
        return TRUE;
    case WM_MOUSEMOVE:
        if (!app.tracking) {
            TRACKMOUSEEVENT track = {sizeof(track), TME_LEAVE, window, 0};
            app.tracking = TrackMouseEvent(&track);
        }
        ui_mouse_move(x, y);
        break;
    case WM_MOUSELEAVE:
        app.tracking = 0;
        ui_mouse_move(-1, -1);
        break;
    case WM_LBUTTONDOWN:
        SetCapture(window);
        ui_mouse_down(x, y, (uint32_t)GetMessageTime());
        break;
    case WM_MBUTTONDOWN: /* the wheel, pressed */
    case WM_RBUTTONDOWN:
        if (ui_grab(x, y)) {
            SetCapture(window);
            SetCursor(LoadCursorW(NULL, IDC_SIZEALL));
        }
        break;
    case WM_MBUTTONUP:
    case WM_RBUTTONUP:
    case WM_LBUTTONUP:
        ui_mouse_up(x, y);
        ReleaseCapture();
        break;
    case WM_CAPTURECHANGED: ui_mouse_up(-1, -1); break;
    case WM_XBUTTONUP: /* the mouse's own way back */
        if (HIWORD(w) == XBUTTON1 && !ui_busy()) ui_back();
        break;
    case WM_MOUSEWHEEL: {
        POINT at = {x, y};
        ScreenToClient(window, &at);
        app.wheel += (short)HIWORD(w);
        int steps = app.wheel / WHEEL_DELTA;
        app.wheel -= steps * WHEEL_DELTA;
        if (steps) ui_wheel(at.x, at.y, -steps);
        break;
    }
    case WM_SYSKEYDOWN:
    case WM_KEYDOWN:
        if (!on_key(w)) return DefWindowProcW(window, message, w, l);
        break;
    case WM_CHAR: on_character((WCHAR)w); break;
    case WM_IME_STARTCOMPOSITION: place_writing(); return DefWindowProcW(window, message, w, l);
    case WM_DROPFILES: {
        static WCHAR path[PATH_MOST];
        char *utf8 = DragQueryFileW((HDROP)w, 0, path, PATH_MOST) ? narrow(path) : NULL;
        DragFinish((HDROP)w);
        if (utf8) ui_open(utf8);
        free(utf8);
        break;
    }
    case WM_TIMER: ui_tick(); break;
    case WM_APP_NOTE:
        if (w) {
            ui_part_use((PartKind)(w - 1), (int)l);
        } else {
            ui_note((void *)l);
            next_step();
        }
        break;
    case WM_GETOBJECT: {
        static const IID accessible = {0x618736E0, 0x3C3D, 0x11CF, {0x81, 0x0C, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71}};
        if ((DWORD)l != (DWORD)OBJID_CLIENT) return DefWindowProcW(window, message, w, l);
        return LresultFromObject(&accessible, w, (IUnknown *)(void *)&acc);
    }
    case WM_CLOSE:
        if (ui_close()) {
            DestroyWindow(window);
            return 0;
        }
        break;
    case WM_DESTROY: PostQuitMessage(0); return 0;
    default: return DefWindowProcW(window, message, w, l);
    }
    settle();
    return 0;
}

/* ---------- start ---------- */

/* Before 2.10 the settings were two files of Windows' own; now they are those of every system. */
static void bring_settings(const char *folder) {
    char from[4096], to[4096], line[4200];
    snprintf(to, sizeof(to), "%s\\theme", folder);
    FILE *there = fopen(to, "rb");
    if (there) {
        fclose(there);
        return;
    }
    snprintf(from, sizeof(from), "%s\\settings.txt", folder);
    FILE *f = fopen(from, "rb");
    if (!f) return;
    while (fgets(line, sizeof(line), f)) {
        char *value = strchr(line, '=');
        if (!value) continue;
        *value++ = '\0';
        if (strcmp(line, "language") != 0 && strcmp(line, "theme") != 0) continue;
        snprintf(to, sizeof(to), "%s\\%s", folder, line);
        FILE *out = fopen(to, "wb");
        if (!out) continue;
        fputs(value, out);
        fclose(out);
    }
    fclose(f);
    snprintf(from, sizeof(from), "%s\\recent.txt", folder);
    snprintf(to, sizeof(to), "%s\\recent", folder);
    WCHAR *a = wide(from), *b = wide(to);
    if (a && b) CopyFileW(a, b, TRUE);
    free(a);
    free(b);
}

static const char *folder_in(const WCHAR *variable, const char *name) {
    static char folders[2][4096];
    static int next;
    char *out = folders[next++ & 1], *base = narrow(_wgetenv(variable));
    int n = base ? snprintf(out, sizeof(folders[0]), *name ? "%s\\%s" : "%s%s", base, name) : 0;
    free(base);
    return n > 0 && (size_t)n < sizeof(folders[0]) ? out : NULL;
}

/* "es-MX" -> "es" */
static const char *language(void) {
    static char code[16];
    WCHAR name[LOCALE_NAME_MAX_LENGTH] = L"";
    if (!GetUserDefaultLocaleName(name, LOCALE_NAME_MAX_LENGTH)) return "en";
    for (size_t i = 0; i + 1 < sizeof(code) && name[i] && name[i] != L'-'; i++) code[i] = (char)name[i];
    return code;
}

int WINAPI WinMain(HINSTANCE instance, HINSTANCE previous, LPSTR line, int show_as) {
    (void)previous;
    (void)line;
    int argc = 0;
    WCHAR **argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    char *path = NULL, *forced_language = NULL, *forced_theme = NULL;
    for (int i = 1; argv && i < argc; i++) {
        static const struct {
            const WCHAR *name;
            int slot;
        } options[] = {{L"--capture", 0}, {L"--steps", 1}, {L"--theme", 2}, {L"--lang", 3}, {L"--package-to", 4}};
        char **const slots[] = {&app.capture_to, &app.steps, &forced_theme, &forced_language, &app.with};
        char **to = &path;
        for (size_t k = 0; k < sizeof(options) / sizeof(options[0]); k++)
            if (wcscmp(argv[i], options[k].name) == 0 && i + 1 < argc) to = slots[options[k].slot], i++, k = sizeof(options) / sizeof(options[0]);
        *to = narrow(argv[i]);
    }
    CoInitializeEx(NULL, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    if (load_fonts() != 0) return 5;
    load_engine(); /* without it the window says so */

    WNDCLASSEXW cls = {sizeof(cls)};
    cls.lpfnWndProc = on_message;
    cls.hInstance = instance;
    cls.hIcon = cls.hIconSm = LoadIconW(instance, MAKEINTRESOURCEW(1));
    cls.lpszClassName = L"KebitxApp";
    RegisterClassExW(&cls);

    /* a capture is the same size on any screen */
    UINT dpi = app.capture_to ? 96 : GetDpiForSystem();
    const char *settings = app.capture_to ? NULL : folder_in(L"APPDATA", "kebitx"), *home = folder_in(L"USERPROFILE", "");
    if (settings) bring_settings(settings);
    const System system = {.symbol = symbol, .start = start, .post = post, .list = list, .show = show, .copy = copy, .paste = paste, .home = home ? home : "C:\\", .settings = settings,
                           .make_folder = make_folder, .dark = is_dark, .pick = pick, .whole = whole, .watch = watch_read};
    int engine = ui_start(&system, language(), (float)dpi / 96);
    if (engine != 0 && app.capture_to) return 2;
    ui_force(forced_language, forced_theme);

    RECT size = {0, 0, MulDiv(1224, (int)dpi, 96), MulDiv(801, (int)dpi, 96)};
    DWORD style = app.capture_to ? WS_POPUP : WS_OVERLAPPEDWINDOW;
    if (!app.capture_to) AdjustWindowRectExForDpi(&size, style, FALSE, WS_EX_ACCEPTFILES, dpi);
    app.window = CreateWindowExW(WS_EX_ACCEPTFILES, L"KebitxApp", L"Kebitx", style, app.capture_to ? -32000 : CW_USEDEFAULT, app.capture_to ? -32000 : CW_USEDEFAULT, size.right - size.left,
                                 size.bottom - size.top, NULL, NULL, instance, NULL);
    if (!app.window) return 1;
    if (!app.capture_to) ui_scale((float)GetDpiForWindow(app.window) / 96);
    paint_frame();
    ShowWindow(app.window, app.capture_to ? SW_SHOWNOACTIVATE : show_as);
    if (path) {
        static char full[PATH_MOST];
        ui_open(whole(path, full, sizeof(full)) == 0 ? full : path);
    } else {
        ui_open(NULL);
    }
    settle();
    next_step();

    MSG message;
    while (GetMessageW(&message, NULL, 0, 0) > 0) {
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    return (int)message.wParam;
}
