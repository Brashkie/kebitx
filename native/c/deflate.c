/* DEFLATE, written: the same steps as kebitx's Rust (crates/kebitx-core/src/codec/deflate.rs), which
 * says why each is there. The same input and effort give the same bytes as the Rust, and the tests
 * compare them (crates/kebitx-core/tests/native.rs).
 *
 * Measured against Rust, Zig and the Rust it replaces on what two conversions of a real world
 * compress: see "The language contest" in README.md. No C library and no memory of its own: the
 * caller gives the state, and the room for what is written. */
#include <stddef.h>
#include <stdint.h>

#define memcpy __builtin_memcpy
#define memset __builtin_memset

#define WINDOW 32768u
#define HASH_BITS 15u
#define MIN_MATCH 3u
#define HASHED 4u
#define MAX_MATCH 258u
#define ENDS 16u
#define BLOCK (1u << 15)
#define MATCH (1u << 31)
#define LITERALS 286
#define DISTANCES 30

static const uint16_t LEN_BASE[29] = {3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258};
static const uint8_t LEN_EXTRA[29] = {0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0};
static const uint16_t DIST_BASE[30] = {1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577};
static const uint8_t DIST_EXTRA[30] = {0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13};
static const uint8_t ORDER[19] = {16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15};
/* the code of each length of a match, from 3 */
static const uint8_t LEN_CODE[256] = {
    0, 1, 2, 3, 4, 5, 6, 7, 8, 8, 9, 9, 10, 10, 11, 11,
    12, 12, 12, 12, 13, 13, 13, 13, 14, 14, 14, 14, 15, 15, 15, 15,
    16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 17, 17, 17,
    18, 18, 18, 18, 18, 18, 18, 18, 19, 19, 19, 19, 19, 19, 19, 19,
    20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20,
    21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21,
    22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22,
    23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23,
    24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24,
    24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24,
    25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25,
    25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25,
    26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26,
    26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26, 26,
    27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27,
    27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 27, 28,
};

static inline unsigned dist_code(unsigned distance) {
    uint32_t d = distance - 1;
    if (d < 4) return d;
    unsigned top = 31 - (unsigned)__builtin_clz(d);
    return top * 2 + ((d >> (top - 1)) & 1);
}

typedef struct { uint8_t *out; size_t len; uint64_t buf; uint32_t count; } Bits;

static inline void put(Bits *w, uint32_t value, uint32_t n) {
    w->buf |= (uint64_t)value << w->count;
    w->count += n;
    if (w->count >= 32) {
        uint32_t low = (uint32_t)w->buf;
        memcpy(w->out + w->len, &low, 4);
        w->len += 4;
        w->buf >>= 32;
        w->count -= 32;
    }
}
static void align(Bits *w) {
    while (w->count > 0) {
        w->out[w->len++] = (uint8_t)w->buf;
        w->buf >>= 8;
        w->count = w->count > 8 ? w->count - 8 : 0;
    }
    w->buf = 0;
}

typedef struct { uint16_t bits[288]; uint8_t lens[288]; } Codes;

static void from_lens(Codes *c, const uint8_t *lens, int n) {
    uint16_t count[16] = {0}, next[16] = {0};
    for (int i = 0; i < n; i++) count[lens[i]]++;
    count[0] = 0;
    for (int l = 1; l < 16; l++) next[l] = (uint16_t)((next[l - 1] + count[l - 1]) << 1);
    for (int i = 0; i < n; i++) {
        uint8_t l = lens[i];
        c->lens[i] = l;
        c->bits[i] = 0;
        if (l > 0) {
            uint16_t code = next[l]++, r = 0;
            for (int b = 0; b < 16; b++) r |= (uint16_t)(((code >> b) & 1) << (15 - b));
            c->bits[i] = (uint16_t)(r >> (16 - l));
        }
    }
}

/* keys of 64 bits, by bytes from the lowest: a byte all of them share is skipped */
static void sort64(uint64_t *a, int n) {
    uint64_t tmp[290];
    uint64_t *src = a, *dst = tmp;
    for (int shift = 0; shift < 64; shift += 8) {
        int count[256] = {0};
        for (int i = 0; i < n; i++) count[(src[i] >> shift) & 255]++;
        if (count[(src[0] >> shift) & 255] == n) continue;
        int at = 0;
        for (int d = 0; d < 256; d++) { int c = count[d]; count[d] = at; at += c; }
        for (int i = 0; i < n; i++) dst[count[(src[i] >> shift) & 255]++] = src[i];
        uint64_t *s = src; src = dst; dst = s;
    }
    if (src != a) memcpy(a, src, (size_t)n * 8);
}

static void best(Codes *c, const uint32_t *freq, int n_sym, unsigned most) {
    uint64_t used[290];
    int n = 0;
    uint8_t lens[288] = {0};
    for (int s = 0; s < n_sym; s++) if (freq[s] > 0) used[n++] = (uint64_t)freq[s] << 16 | (uint64_t)s;
    while (n < 2) {
        uint64_t other = (n == 1 && (used[0] & 0xFFFF) == 0) ? 1 : 0;
        used[n++] = 1ull << 16 | other;
    }
    sort64(used, n);
    uint64_t weight[580];
    int parent[580];
    uint32_t depth[580];
    for (int i = 0; i < n; i++) weight[i] = used[i] >> 16;
    int leaf = 0, joined = n;
    for (int new_ = n; new_ < n * 2 - 1; new_++) {
        uint64_t sum = 0;
        for (int k = 0; k < 2; k++) {
            int take_leaf = leaf < n && (joined >= new_ || weight[leaf] <= weight[joined]);
            int *from = take_leaf ? &leaf : &joined;
            sum += weight[*from];
            parent[*from] = new_;
            (*from)++;
        }
        weight[new_] = sum;
    }
    depth[n * 2 - 2] = 0;
    for (int i = n * 2 - 3; i >= 0; i--) depth[i] = depth[parent[i]] + 1;
    uint32_t count[33] = {0};
    for (int i = 0; i < n; i++) count[depth[i] < most ? depth[i] : most]++;
    uint64_t full = 1ull << most, space = 0;
    for (unsigned l = 1; l <= most; l++) space += (uint64_t)count[l] << (most - l);
    while (space > full) {
        unsigned from = 0;
        for (unsigned l = most - 1; l >= 1; l--) if (count[l] > 0) { from = l; break; }
        if (!from) break;
        count[from]--, count[from + 1]++;
        space -= 1ull << (most - from - 1);
    }
    while (space < full) {
        unsigned up = 0;
        for (unsigned l = 2; l <= most; l++) if (count[l] > 0 && space + (1ull << (most - l)) <= full) { up = l; break; }
        if (!up) break;
        count[up]--, count[up - 1]++;
        space += 1ull << (most - up);
    }
    unsigned l = most;
    for (int i = 0; i < n; i++) {
        while (count[l] == 0) l--;
        lens[used[i] & 0xFFFF] = (uint8_t)l;
        count[l]--;
    }
    from_lens(c, lens, n_sym);
}

static uint64_t cost(const Codes *c, const uint32_t *freq, int n) {
    uint64_t sum = 0;
    for (int i = 0; i < n; i++) sum += (uint64_t)freq[i] * c->lens[i];
    return sum;
}

typedef struct { uint8_t s, extra, n; } Run;
static int run_lengths(const uint8_t *lens, int len, Run *out) {
    int k = 0, i = 0;
    while (i < len) {
        uint8_t value = lens[i];
        int run = 0;
        while (i + run < len && lens[i + run] == value) run++;
        i += run;
        int left = run;
        if (value == 0) {
            while (left >= 3) {
                int n = left < 138 ? left : 138;
                out[k++] = n <= 10 ? (Run){17, (uint8_t)(n - 3), 3} : (Run){18, (uint8_t)(n - 11), 7};
                left -= n;
            }
        } else {
            out[k++] = (Run){value, 0, 0};
            left--;
            while (left >= 3) {
                int n = left < 6 ? left : 6;
                out[k++] = (Run){16, (uint8_t)(n - 3), 2};
                left -= n;
            }
        }
        while (left-- > 0) out[k++] = (Run){value, 0, 0};
    }
    return k;
}

typedef struct {
    uint32_t tokens[BLOCK];
    size_t count;
    uint32_t lit[LITERALS], dist[DISTANCES];
    uint64_t extra;
    size_t start;
} Block;

typedef struct {
    uint32_t head[1u << HASH_BITS];
    uint32_t prev[WINDOW];
    uint32_t base;
} Chains;

/* What is kept from one input to the next: the caller's, one for each thread. */
typedef struct { Chains chains; Block block; Codes fixed_lit, fixed_dist, lit, dist, meta; uint32_t ready; } Kept;

static inline void add(Block *b, uint32_t t) { b->tokens[b->count % BLOCK] = t; b->count++; }
static inline void literal(Block *b, uint8_t byte) { b->lit[byte]++; add(b, byte); }
static inline void found(Block *b, unsigned length, unsigned distance) {
    unsigned l = LEN_CODE[length - MIN_MATCH], d = dist_code(distance);
    b->lit[257 + l]++;
    b->dist[d]++;
    b->extra += (uint64_t)LEN_EXTRA[l] + DIST_EXTRA[d];
    add(b, MATCH | (uint32_t)(length - MIN_MATCH) << 16 | (uint32_t)(distance - 1));
}

static void tokens_with(const Block *b, Bits *w, const Codes *lit, const Codes *dist) {
    for (size_t i = 0; i < b->count; i++) {
        uint32_t token = b->tokens[i];
        if (!(token & MATCH)) { put(w, lit->bits[token], lit->lens[token]); continue; }
        unsigned over = token >> 16 & 0xFF, distance = (token & 0xFFFF) + 1;
        unsigned l = LEN_CODE[over], d = dist_code(distance);
        uint32_t n = lit->lens[257 + l], extra = over + MIN_MATCH - LEN_BASE[l];
        put(w, lit->bits[257 + l] | extra << n, n + LEN_EXTRA[l]);
        n = dist->lens[d];
        extra = distance - DIST_BASE[d];
        put(w, dist->bits[d] | extra << n, n + DIST_EXTRA[d]);
    }
    put(w, lit->bits[256], lit->lens[256]);
}

/* 0 when what the block takes is more than the room left */
static int write_block(Block *b, Bits *w, const uint8_t *data, size_t len, int last, Kept *k, size_t room) {
    b->lit[256] = 1;
    Codes *lit = &k->lit, *dist = &k->dist, *meta = &k->meta;
    best(lit, b->lit, LITERALS, 15);
    best(dist, b->dist, DISTANCES, 15);
    int lits = LITERALS, dists = DISTANCES;
    while (lits > 257 && lit->lens[lits - 1] == 0) lits--;
    while (dists > 1 && dist->lens[dists - 1] == 0) dists--;
    uint8_t lens[LITERALS + DISTANCES];
    memcpy(lens, lit->lens, (size_t)lits);
    memcpy(lens + lits, dist->lens, (size_t)dists);
    Run runs[LITERALS + DISTANCES];
    int nruns = run_lengths(lens, lits + dists, runs);
    uint32_t freq[19] = {0};
    for (int i = 0; i < nruns; i++) freq[runs[i].s]++;
    best(meta, freq, 19, 7);
    int sent = 19;
    while (sent > 0 && meta->lens[ORDER[sent - 1]] == 0) sent--;
    if (sent < 4) sent = 4;
    uint64_t header = 14 + (uint64_t)sent * 3 + cost(meta, freq, 19);
    for (int i = 0; i < nruns; i++) header += runs[i].n;
    uint64_t own = header + cost(lit, b->lit, LITERALS) + cost(dist, b->dist, DISTANCES);
    uint64_t plain = cost(&k->fixed_lit, b->lit, LITERALS) + cost(&k->fixed_dist, b->dist, DISTANCES);
    size_t pieces = (len + 65534) / 65535;
    uint64_t stored = ((uint64_t)len + (pieces ? pieces : 1) * 5) * 8;
    uint64_t coded = (own < plain ? own : plain) + b->extra;
    /* the bits it takes, and the most the bit buffer and alignment add */
    if (((stored < coded ? stored : coded) + 3) / 8 + 16 > room - w->len) return 0;
    if (stored < coded) {
        for (size_t p = 0; p < pieces; p++) {
            size_t from = p * 65535, n = len - from < 65535 ? len - from : 65535;
            put(w, (uint32_t)(last && p + 1 == pieces), 3);
            align(w);
            uint16_t x = (uint16_t)n, nx = (uint16_t)~x;
            memcpy(w->out + w->len, &x, 2);
            memcpy(w->out + w->len + 2, &nx, 2);
            memcpy(w->out + w->len + 4, data + from, n);
            w->len += 4 + n;
        }
    } else if (plain <= own) {
        put(w, (uint32_t)last | 1 << 1, 3);
        tokens_with(b, w, &k->fixed_lit, &k->fixed_dist);
    } else {
        put(w, (uint32_t)last | 2 << 1, 3);
        put(w, (uint32_t)lits - 257, 5);
        put(w, (uint32_t)dists - 1, 5);
        put(w, (uint32_t)sent - 4, 4);
        for (int i = 0; i < sent; i++) put(w, meta->lens[ORDER[i]], 3);
        for (int i = 0; i < nruns; i++) {
            put(w, meta->bits[runs[i].s], meta->lens[runs[i].s]);
            put(w, runs[i].extra, runs[i].n);
        }
        tokens_with(b, w, lit, dist);
    }
    b->start += len;
    b->count = 0;
    memset(b->lit, 0, sizeof b->lit);
    memset(b->dist, 0, sizeof b->dist);
    b->extra = 0;
    return 1;
}

static inline int four(const uint8_t *data, size_t len, size_t at, uint32_t *v) {
    if (at + HASHED > len) return 0;
    memcpy(v, data + at, 4);
    return 1;
}
static inline size_t hash(uint32_t four) { return (size_t)((four * 0x9E3779B1u) >> (32 - HASH_BITS)); }
static inline void insert(Chains *c, const uint8_t *data, size_t len, size_t at) {
    uint32_t f;
    if (four(data, len, at, &f)) {
        size_t h = hash(f);
        c->prev[at % WINDOW] = c->head[h];
        c->head[h] = c->base + (uint32_t)at;
    }
}
static inline size_t same_bytes(const uint8_t *a, const uint8_t *b, size_t most) {
    size_t i = 0;
    for (; i + 8 <= most; i += 8) {
        uint64_t x, y;
        memcpy(&x, a + i, 8);
        memcpy(&y, b + i, 8);
        if (x != y) return i + (size_t)(__builtin_ctzll(x ^ y) / 8);
    }
    while (i < most && a[i] == b[i]) i++;
    return i;
}

/* 1 and the match in *length, *distance; 0 when none is longer than `over` */
static inline int longest(Chains *c, const uint8_t *data, size_t len, size_t at, size_t over, unsigned chain,
                          size_t nice, size_t *out_len, size_t *out_dist) {
    uint32_t f;
    if (!four(data, len, at, &f)) return 0;
    size_t h = hash(f);
    uint32_t candidate = c->head[h];
    c->prev[at % WINDOW] = candidate;
    uint32_t now = c->base + (uint32_t)at;
    c->head[h] = now;
    size_t most = len - at < MAX_MATCH ? len - at : MAX_MATCH;
    size_t best_ = over > HASHED - 1 ? over : HASHED - 1;
    if (best_ >= most) return 0;
    const uint8_t *here = data + at;
    size_t enough = nice < most ? nice : most;
    uint32_t end;
    memcpy(&end, here + best_ + 1 - HASHED, 4);
    size_t from = 0;
    for (unsigned i = 0; i < chain; i++) {
        size_t back = (size_t)(uint32_t)(now - candidate);
        if (candidate < c->base || back == 0 || back > WINDOW) break;
        size_t place = at - back;
        uint32_t there;
        if (four(data, len, place + best_ + 1 - HASHED, &there) && there == end) {
            size_t length = same_bytes(data + place, here, most);
            if (length > best_) {
                best_ = length, from = back;
                if (length >= enough) break;
                memcpy(&end, here + best_ + 1 - HASHED, 4);
            }
        }
        uint32_t before = c->prev[(candidate - c->base) % WINDOW];
        if (before >= candidate) break;
        candidate = before;
    }
    if (!from) return 0;
    *out_len = best_, *out_dist = from;
    return 1;
}

/* The bytes of a state, given zeroed and 8-aligned, for one thread at a time. */
size_t kebitx_native_deflate_state(void) { return sizeof(Kept); }

/* `data` as raw DEFLATE, in `out`, with `room` bytes there: 1 and how many were written, or 0 when
 * they do not fit (what is in `out` then is of no use, and the state is ready for another input). */
int kebitx_native_deflate(void *state, const uint8_t *data, size_t len, unsigned chain, size_t nice, size_t lazy,
                          uint8_t *out, size_t room, size_t *written) {
    Kept *k = state;
    if (!k->ready) {
        uint8_t lens[288];
        for (int i = 0; i < 288; i++) lens[i] = i < 144 ? 8 : i < 256 ? 9 : i < 280 ? 7 : 8;
        from_lens(&k->fixed_lit, lens, 288);
        memset(lens, 5, 32);
        from_lens(&k->fixed_dist, lens, 32);
        k->chains.base = 1;
        k->ready = 1;
    }
    Chains *ch = &k->chains;
    Block *b = &k->block;
    Bits w = {out, 0, 0, 0};
    int fits = 1;
    if ((size_t)(UINT32_MAX - ch->base) < len + WINDOW) {
        memset(ch, 0, sizeof *ch);
        ch->base = 1;
    }
    b->start = 0;
    size_t at = 0;
    while (at < len) {
        size_t length, distance;
        if (!longest(ch, data, len, at, 0, chain, nice, &length, &distance)) {
            literal(b, data[at]);
            at++;
        } else {
            size_t known = at;
            while (length < lazy && at + 1 < len) {
                known = at + 1;
                size_t nl, nd;
                if (!longest(ch, data, len, at + 1, length, chain, nice, &nl, &nd)) break;
                literal(b, data[at]);
                at++;
                length = nl, distance = nd;
            }
            found(b, (unsigned)length, (unsigned)distance);
            size_t end = at + length, first = known + 1;
            if (length > ENDS * 2) {
                for (size_t p = first; p < at + ENDS; p++) insert(ch, data, len, p);
                for (size_t p = end - ENDS; p < end; p++) insert(ch, data, len, p);
            } else {
                for (size_t p = first; p < end; p++) insert(ch, data, len, p);
            }
            at = end;
        }
        if (b->count >= BLOCK - MAX_MATCH && at < len) {
            size_t from = b->start;
            fits = write_block(b, &w, data + from, at - from, 0, k, room);
            if (!fits) break;
        }
    }
    if (fits) fits = write_block(b, &w, data + b->start, len - b->start, 1, k, room);
    ch->base += (uint32_t)len + 1;
    if (fits) align(&w);
    else {
        /* as a block written leaves it */
        b->count = 0;
        memset(b->lit, 0, sizeof b->lit);
        memset(b->dist, 0, sizeof b->dist);
        b->extra = 0;
        return 0;
    }
    *written = w.len;
    return 1;
}
