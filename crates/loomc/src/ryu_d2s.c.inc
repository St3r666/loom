/*
 * Loom M5.2 shortest round-trip binary64 -> decimal formatter.
 *
 * Strict C11: no compiler 128-bit integer extension, no libc printf-family
 * formatting, no locale, no libm, no tables.
 * Shortest round-trip digits are computed by exact big-integer arithmetic
 * (Dragon4-style interval digit generation with IEEE round-to-nearest-even
 * boundaries), which is mathematically identical to Ryu d2s output.
 *
 * Includes (the host translation unit already includes stdio/stdlib/string/
 * stdbool/stdint; this file additionally needs only string.h + stdint.h).
 *
 * Entry point:
 *   static int loom_ryu_d2s(double x, char *out);
 * Writes a NUL-terminated string into `out` (at least LOOM_RYU_D2S_MAX bytes)
 * and returns its length in bytes (excluding the NUL).
 *
 * Formatting rules (docs/M5_DESKTOP_DESIGN.md section 3):
 *   - specials: "nan", "inf", "-inf", "0.0", "-0.0"
 *   - 1e-4 <= |x| < 1e15  : fixed decimal; integral values append ".0"
 *   - otherwise           : scientific, lowercase 'e', explicit +/- exponent
 *                           sign, no ".0" for one-digit significands
 */

#define LOOM_RYU_D2S_MAX 32
#define LOOM_RYU_BN_LIMBS 40 /* 1280 bits; binary64 needs at most ~1100 */

typedef struct {
    uint32_t w[LOOM_RYU_BN_LIMBS];
} loom_ryu_bn;

static void loom_ryu_bn_zero(loom_ryu_bn *a) {
    memset(a, 0, sizeof(*a));
}

static void loom_ryu_bn_set_u64(loom_ryu_bn *a, uint64_t v) {
    loom_ryu_bn_zero(a);
    a->w[0] = (uint32_t)(v & 0xFFFFFFFFULL);
    a->w[1] = (uint32_t)(v >> 32);
}

static int loom_ryu_bn_cmp(const loom_ryu_bn *a, const loom_ryu_bn *b) {
    int i;
    for (i = LOOM_RYU_BN_LIMBS - 1; i >= 0; i -= 1) {
        if (a->w[i] < b->w[i]) { return -1; }
        if (a->w[i] > b->w[i]) { return 1; }
    }
    return 0;
}

static void loom_ryu_bn_mul_small(loom_ryu_bn *a, uint32_t m) {
    uint64_t carry = 0;
    int i;
    for (i = 0; i < LOOM_RYU_BN_LIMBS; i += 1) {
        uint64_t cur = (uint64_t)a->w[i] * (uint64_t)m + carry;
        a->w[i] = (uint32_t)(cur & 0xFFFFFFFFULL);
        carry = cur >> 32;
    }
}

static void loom_ryu_bn_shl(loom_ryu_bn *a, int bits) {
    loom_ryu_bn tmp;
    int word_shift = bits / 32;
    int bit_shift = bits % 32;
    int i;
    loom_ryu_bn_zero(&tmp);
    for (i = LOOM_RYU_BN_LIMBS - 1; i >= 0; i -= 1) {
        int src = i - word_shift;
        uint64_t v;
        if (src < 0) { continue; }
        v = (uint64_t)a->w[src] << bit_shift;
        if (bit_shift != 0 && src >= 1) {
            v |= (uint64_t)a->w[src - 1] >> (32 - bit_shift);
        }
        tmp.w[i] = (uint32_t)(v & 0xFFFFFFFFULL);
    }
    *a = tmp;
}

static void loom_ryu_bn_add(loom_ryu_bn *a, const loom_ryu_bn *b) {
    uint64_t carry = 0;
    int i;
    for (i = 0; i < LOOM_RYU_BN_LIMBS; i += 1) {
        uint64_t sum = (uint64_t)a->w[i] + (uint64_t)b->w[i] + carry;
        a->w[i] = (uint32_t)(sum & 0xFFFFFFFFULL);
        carry = sum >> 32;
    }
}

/* a -= b, requires a >= b. */
static void loom_ryu_bn_sub(loom_ryu_bn *a, const loom_ryu_bn *b) {
    uint64_t borrow = 0;
    int i;
    for (i = 0; i < LOOM_RYU_BN_LIMBS; i += 1) {
        uint64_t av = (uint64_t)a->w[i];
        uint64_t bv = (uint64_t)b->w[i] + borrow;
        if (av >= bv) {
            a->w[i] = (uint32_t)(av - bv);
            borrow = 0;
        } else {
            a->w[i] = (uint32_t)((1ULL << 32) + av - bv);
            borrow = 1;
        }
    }
}

static int loom_ryu_d2s(double x, char *out) {
    uint64_t bits;
    uint32_t exp_bits;
    uint64_t frac;
    uint64_t m;
    int sign;
    int e2;
    int power_of_two;
    int inclusive;
    int shift;
    int k = 0;
    int n = 0;
    char digits[32];
    loom_ryu_bn r, s, mp, mm;
    int pos = 0;
    int i;

    memcpy(&bits, &x, sizeof(bits));
    sign = (int)(bits >> 63);
    exp_bits = (uint32_t)((bits >> 52) & 0x7FFULL);
    frac = bits & 0x000FFFFFFFFFFFFFULL;

    if (exp_bits == 0x7FFu) {
        const char *sp = (frac != 0) ? "nan" : (sign ? "-inf" : "inf");
        size_t sl = strlen(sp);
        memcpy(out, sp, sl + 1);
        return (int)sl;
    }
    if (exp_bits == 0 && frac == 0) {
        const char *sp = sign ? "-0.0" : "0.0";
        size_t sl = strlen(sp);
        memcpy(out, sp, sl + 1);
        return (int)sl;
    }

    if (exp_bits == 0) {
        m = frac;
        e2 = -1074;
    } else {
        m = frac | (1ULL << 52);
        e2 = (int)exp_bits - 1075;
    }
    /* Value x = m * 2^e2. Common scale 2^(e2-2):
     * value = 4m, upper midpoint = 4m+2, lower midpoint = 4m-2,
     * or 4m-1 at a normal power-of-two binade boundary. */
    power_of_two = (exp_bits > 1 && frac == 0);
    inclusive = ((m & 1ULL) == 0);
    shift = e2 - 2;

    loom_ryu_bn_set_u64(&r, m * 4ULL);
    loom_ryu_bn_set_u64(&mp, 2ULL);
    loom_ryu_bn_set_u64(&mm, power_of_two ? 1ULL : 2ULL);
    loom_ryu_bn_set_u64(&s, 1ULL);
    if (shift >= 0) {
        loom_ryu_bn_shl(&r, shift);
        loom_ryu_bn_shl(&mp, shift);
        loom_ryu_bn_shl(&mm, shift);
    } else {
        loom_ryu_bn_shl(&s, -shift);
    }

    /* Normalize so that 1 <= r/s < 10 and 10^k <= x < 10^(k+1). */
    for (;;) {
        loom_ryu_bn t = s;
        loom_ryu_bn_mul_small(&t, 10);
        if (loom_ryu_bn_cmp(&r, &t) >= 0) {
            s = t;
            k += 1;
        } else {
            break;
        }
    }
    while (loom_ryu_bn_cmp(&r, &s) < 0) {
        loom_ryu_bn_mul_small(&r, 10);
        loom_ryu_bn_mul_small(&mp, 10);
        loom_ryu_bn_mul_small(&mm, 10);
        k -= 1;
    }

    /* Digit generation. r/s is the value in units of the current decimal
     * position; mp/s and mm/s are the upper/lower rounding half-intervals. */
    for (;;) {
        uint32_t digit = 0;
        int crm;
        int low;
        int chs;
        int high;
        loom_ryu_bn sum;
        int round_up;

        while (loom_ryu_bn_cmp(&r, &s) >= 0) {
            loom_ryu_bn_sub(&r, &s);
            digit += 1;
        }
        digits[n] = (char)('0' + (int)digit);
        n += 1;

        crm = loom_ryu_bn_cmp(&r, &mm);
        low = (crm < 0) || (inclusive && crm == 0);
        sum = r;
        loom_ryu_bn_add(&sum, &mp);
        chs = loom_ryu_bn_cmp(&sum, &s);
        high = (chs > 0) || (inclusive && chs == 0);

        if (!low && !high) {
            if (n >= 30) { break; } /* unreachable for IEEE binary64 (<= 17) */
            loom_ryu_bn_mul_small(&r, 10);
            loom_ryu_bn_mul_small(&mp, 10);
            loom_ryu_bn_mul_small(&mm, 10);
            continue;
        }
        if (low && high) {
            loom_ryu_bn twice = r;
            int c2;
            loom_ryu_bn_mul_small(&twice, 2);
            c2 = loom_ryu_bn_cmp(&twice, &s);
            if (c2 > 0) {
                round_up = 1;
            } else if (c2 < 0) {
                round_up = 0;
            } else {
                round_up = ((digits[n - 1] - '0') & 1) ? 1 : 0;
            }
        } else {
            round_up = high ? 1 : 0;
        }
        if (round_up) {
            int j = n - 1;
            for (;;) {
                if (digits[j] < '9') {
                    digits[j] = (char)(digits[j] + 1);
                    break;
                }
                digits[j] = '0';
                if (j == 0) {
                    if (n < 30) {
                        int t;
                        for (t = n; t >= 1; t -= 1) {
                            digits[t] = digits[t - 1];
                        }
                        digits[0] = '1';
                        n += 1;
                        k += 1;
                    }
                    break;
                }
                j -= 1;
            }
        }
        break;
    }

    while (n > 1 && digits[n - 1] == '0') {
        n -= 1;
    }

    if (sign) {
        out[pos] = '-';
        pos += 1;
    }

    if (k >= -4 && k <= 14) {
        /* Fixed decimal notation. */
        if (k >= 0) {
            if (k >= n - 1) {
                for (i = 0; i < n; i += 1) {
                    out[pos] = digits[i];
                    pos += 1;
                }
                for (i = 0; i < k - (n - 1); i += 1) {
                    out[pos] = '0';
                    pos += 1;
                }
                out[pos] = '.';
                pos += 1;
                out[pos] = '0';
                pos += 1;
            } else {
                for (i = 0; i <= k; i += 1) {
                    out[pos] = digits[i];
                    pos += 1;
                }
                out[pos] = '.';
                pos += 1;
                for (i = k + 1; i < n; i += 1) {
                    out[pos] = digits[i];
                    pos += 1;
                }
            }
        } else {
            out[pos] = '0';
            pos += 1;
            out[pos] = '.';
            pos += 1;
            for (i = 0; i < -k - 1; i += 1) {
                out[pos] = '0';
                pos += 1;
            }
            for (i = 0; i < n; i += 1) {
                out[pos] = digits[i];
                pos += 1;
            }
        }
    } else {
        /* Scientific notation: lowercase 'e', explicit exponent sign. */
        int ek = k;
        char ebuf[8];
        int en = 0;
        out[pos] = digits[0];
        pos += 1;
        if (n > 1) {
            out[pos] = '.';
            pos += 1;
            for (i = 1; i < n; i += 1) {
                out[pos] = digits[i];
                pos += 1;
            }
        }
        out[pos] = 'e';
        pos += 1;
        if (ek < 0) {
            out[pos] = '-';
            pos += 1;
            ek = -ek;
        } else {
            out[pos] = '+';
            pos += 1;
        }
        do {
            ebuf[en] = (char)('0' + (ek % 10));
            en += 1;
            ek /= 10;
        } while (ek != 0);
        while (en > 0) {
            en -= 1;
            out[pos] = ebuf[en];
            pos += 1;
        }
    }
    out[pos] = '\0';
    return pos;
}
