/* The two checksums a world is full of, with the instructions x86-64 processors have for them:
 * Adler-32 (each zlib stream) 32 bytes a step, and CRC-32C (each LevelDB block) 8 bytes a step.
 *
 * Measured against kebitx's Rust, Zig's vectors and assembly on the same bytes: see "The language
 * contest" in README.md. Where the processor does not have them, or is another kind, each
 * answers 0 and Rust does it. No C library: only what the compiler itself has. */
#include <stddef.h>
#include <stdint.h>

#if defined(__x86_64__)
#include <cpuid.h>
#include <nmmintrin.h>
#include <tmmintrin.h>

static int has(unsigned bit) {
    unsigned a, b, c, d;
    return __get_cpuid(1, &a, &b, &c, &d) && (c & bit) != 0;
}

__attribute__((target("ssse3"))) static uint32_t adler(const uint8_t *p, size_t n) {
    const __m128i high = _mm_setr_epi8(32, 31, 30, 29, 28, 27, 26, 25, 24, 23, 22, 21, 20, 19, 18, 17);
    const __m128i low = _mm_setr_epi8(16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1);
    const __m128i one = _mm_set1_epi16(1), zero = _mm_setzero_si128();
    uint32_t a = 1, b = 0, sum[4];
    while (n >= 32) {
        /* the most steps before a sum of 32 bits could overflow */
        size_t steps = n / 32 < 173 ? n / 32 : 173;
        n -= steps * 32;
        __m128i before = _mm_set_epi32(0, 0, 0, (int)(a * (uint32_t)steps));
        __m128i va = zero, vb = _mm_set_epi32(0, 0, 0, (int)b);
        for (; steps; steps--, p += 32) {
            __m128i x = _mm_loadu_si128((const __m128i *)p), y = _mm_loadu_si128((const __m128i *)(p + 16));
            before = _mm_add_epi32(before, va);
            va = _mm_add_epi32(va, _mm_add_epi32(_mm_sad_epu8(x, zero), _mm_sad_epu8(y, zero)));
            vb = _mm_add_epi32(vb, _mm_madd_epi16(_mm_maddubs_epi16(x, high), one));
            vb = _mm_add_epi32(vb, _mm_madd_epi16(_mm_maddubs_epi16(y, low), one));
        }
        vb = _mm_add_epi32(vb, _mm_slli_epi32(before, 5));
        _mm_storeu_si128((__m128i *)sum, va);
        a = (a + sum[0] + sum[1] + sum[2] + sum[3]) % 65521;
        _mm_storeu_si128((__m128i *)sum, vb);
        b = (sum[0] + sum[1] + sum[2] + sum[3]) % 65521;
    }
    while (n--) {
        a += *p++;
        b += a;
    }
    return (b % 65521) << 16 | a % 65521;
}

__attribute__((target("sse4.2,crc32"))) static uint32_t crc(uint32_t start, const uint8_t *p, size_t n) {
    uint64_t c = start;
    for (; n >= 8; n -= 8, p += 8) {
        uint64_t v;
        __builtin_memcpy(&v, p, 8);
        c = _mm_crc32_u64(c, v);
    }
    while (n--) c = _mm_crc32_u8((uint32_t)c, *p++);
    return (uint32_t)c;
}

int kebitx_native_adler32(const uint8_t *data, size_t size, uint32_t *out) {
    if (!has(bit_SSSE3)) return 0;
    *out = adler(data, size);
    return 1;
}

/* `state`: what the bytes before left, with no inversion at either end. */
int kebitx_native_crc32c(uint32_t state, const uint8_t *data, size_t size, uint32_t *out) {
    if (!has(bit_SSE4_2)) return 0;
    *out = crc(state, data, size);
    return 1;
}
#else
int kebitx_native_adler32(const uint8_t *data, size_t size, uint32_t *out) {
    (void)data, (void)size, (void)out;
    return 0;
}
int kebitx_native_crc32c(uint32_t state, const uint8_t *data, size_t size, uint32_t *out) {
    (void)state, (void)data, (void)size, (void)out;
    return 0;
}
#endif
