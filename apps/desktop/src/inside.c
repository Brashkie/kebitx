/* See inside.h. Only their names matter here: what each one takes is said where it is called. */
#include "inside.h"

#include <stddef.h>
#include <string.h>

#define EACH(X)                                                                                                                                                                       \
    X(kebitx_report_with_progress) X(kebitx_repair_plan) X(kebitx_repair_plan_of) X(kebitx_repair_view) X(kebitx_repair_apply) X(kebitx_repair_undo) X(kebitx_places) X(kebitx_package) X(kebitx_world) X(kebitx_convert_plan)     \
        X(kebitx_convert) X(kebitx_compare) X(kebitx_gallery) X(kebitx_view_open) X(kebitx_view_draw) X(kebitx_view_animations) X(kebitx_view_put) X(kebitx_view_slide) X(kebitx_view_asks) X(kebitx_view_say) X(kebitx_view_close) X(kebitx_build) X(kebitx_string_free) X(kebitx_set_language) X(kebitx_languages) X(kebitx_tr)

#define DECLARE(name) extern void name(void);
EACH(DECLARE)

void *inside_symbol(const char *wanted) {
#define ROW(name) {#name, name},
    static const struct {
        const char *name;
        void (*function)(void);
    } all[] = {EACH(ROW)};
    for (size_t i = 0; i < sizeof(all) / sizeof(all[0]); i++)
        if (strcmp(all[i].name, wanted) == 0) return (void *)all[i].function;
    return NULL;
}
