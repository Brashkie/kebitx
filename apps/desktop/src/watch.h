/* What this computer is doing: its processor and its memory, and of them what Minecraft and Kebitx
 * take. Read from the system itself, and only while somebody looks. Nothing of any other program
 * is kept or told: their names are looked at to find the game, and no more. */
#ifndef KEBITX_APP_WATCH_H
#define KEBITX_APP_WATCH_H

#include <stdint.h>

typedef enum { WATCH_KEBITX, WATCH_BEDROCK, WATCH_JAVA, WATCH_KINDS } WatchKind;

typedef struct {
    int there;         /* is it open? */
    double cpu;        /* of the whole processor, 0 to 100; less than 0: not known yet */
    double gpu;        /* of the graphics card, the same */
    uint64_t memory;   /* bytes that are its own, and no other program's */
    uint64_t reads;    /* bytes a second from the disk, and to it */
    uint64_t writes;
    double open_for;   /* seconds since it was opened */
    int threads;
} WatchOne;

typedef struct Watch {
    double cpu;              /* of the whole processor, 0 to 100; less than 0: not known yet */
    int cores;
    uint64_t memory, memory_used; /* bytes the computer has, and those in use; 0: not known */
    WatchOne each[WATCH_KINDS];
} Watch;

/* Reads it all now. What is by the second is since the last time: the first has none. Returns 0 if
 * the system says nothing. From one thread only. */
int watch_read(Watch *out);

/* Forgets the last time: the next is a first one again. */
void watch_rest(void);

#endif
