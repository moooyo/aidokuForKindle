#include <arm_neon.h>
#include <stddef.h>
#include <stdint.h>

/* Lanes are adjacent output columns, never taps of the same column. The
 * caller supplies consecutive source rows spaced by `stride` bytes and disables
 * FP contraction. */
void aidoku_cover_weighted_rows_strided(float *restrict out, const uint8_t *restrict src,
                                        size_t width, size_t stride,
                                        const float *restrict weights, size_t taps) {
    if (taps == 0) return;
    size_t x = 0;
    for (; width - x >= 8; x += 8) {
        float32x4_t lo = vld1q_f32(out + x);
        float32x4_t hi = vld1q_f32(out + x + 4);
        for (size_t t = 0; t < taps; ++t) {
            uint16x8_t u = vmovl_u8(vld1_u8(src + t * stride + x));
            float32x4_t a = vcvtq_f32_u32(vmovl_u16(vget_low_u16(u)));
            float32x4_t b = vcvtq_f32_u32(vmovl_u16(vget_high_u16(u)));
            lo = vaddq_f32(lo, vmulq_n_f32(a, weights[t]));
            hi = vaddq_f32(hi, vmulq_n_f32(b, weights[t]));
        }
        vst1q_f32(out + x, lo);
        vst1q_f32(out + x + 4, hi);
    }
    for (; x < width; ++x) {
        float sum = out[x];
        for (size_t t = 0; t < taps; ++t) sum += (float)src[t * stride + x] * weights[t];
        out[x] = sum;
    }
}

void aidoku_cover_weighted_rows(float *restrict out, const uint8_t *restrict src,
                                size_t width, const float *restrict weights, size_t taps) {
    aidoku_cover_weighted_rows_strided(out, src, width, width, weights, taps);
}

static inline uint16x4_t cover_luma4(uint16x4_t red, uint16x4_t green, uint16x4_t blue) {
    uint32x4_t n = vmull_n_u16(red, 1063);
    n = vmlal_n_u16(n, green, 3576);
    n = vmlal_n_u16(n, blue, 361);
    /* image 0.25.10's (2126R + 7152G + 722B)/10000 simplifies to n/5000.
     * n <= 1275000. The reciprocal's maximum positive error, measured in
     * quotient units, is 1275000*(429497*5000-2^31)/(5000*2^31) < 1/5000.
     * The high doubling multiply therefore gives the exact integer floor. */
    int32x4_t q = vqdmulhq_n_s32(vreinterpretq_s32_u32(n), 429497);
    return vmovn_u32(vreinterpretq_u32_s32(q));
}

void aidoku_cover_rgb8_luma(uint8_t *restrict out, const uint8_t *restrict src, size_t count) {
    size_t x = 0;
    for (; count - x >= 8; x += 8) {
        uint8x8x3_t rgb = vld3_u8(src + 3 * x);
        uint16x8_t r = vmovl_u8(rgb.val[0]);
        uint16x8_t g = vmovl_u8(rgb.val[1]);
        uint16x8_t b = vmovl_u8(rgb.val[2]);
        uint16x4_t lo = cover_luma4(vget_low_u16(r), vget_low_u16(g), vget_low_u16(b));
        uint16x4_t hi = cover_luma4(vget_high_u16(r), vget_high_u16(g), vget_high_u16(b));
        vst1_u8(out + x, vmovn_u16(vcombine_u16(lo, hi)));
    }
    for (; x < count; ++x) {
        const uint8_t *p = src + 3 * x;
        out[x] = (uint8_t)((2126u * p[0] + 7152u * p[1] + 722u * p[2]) / 10000u);
    }
}

/* Exact reader RGB8 -> luma: (54*R + 183*G + 19*B + 128) >> 8.
 * Max sum is 256*255 = 65280 <= 65535; vrshrn_n_u16 computes (sum + 128) >> 8
 * bit-identically to the scalar u32 formula for every 8-bit RGB triplet. */
void aidoku_reader_rgb8_luma(uint8_t *restrict out, const uint8_t *restrict src, size_t count) {
    const uint8x8_t wr = vdup_n_u8(54);
    const uint8x8_t wg = vdup_n_u8(183);
    const uint8x8_t wb = vdup_n_u8(19);
    size_t x = 0;
    for (; count - x >= 8; x += 8) {
        uint8x8x3_t rgb = vld3_u8(src + 3 * x);
        uint16x8_t sum = vmull_u8(rgb.val[0], wr);
        sum = vmlal_u8(sum, rgb.val[1], wg);
        sum = vmlal_u8(sum, rgb.val[2], wb);
        vst1_u8(out + x, vrshrn_n_u16(sum, 8));
    }
    for (; x < count; ++x) {
        const uint8_t *p = src + 3 * x;
        out[x] = (uint8_t)((54u * p[0] + 183u * p[1] + 19u * p[2] + 128u) >> 8);
    }
}

/* First-batch variant of aidoku_cover_weighted_rows_strided: initializes `out` from tap 0
 * instead of requiring a prior zero-fill + load of `out`. Exact same f32 sequence
 * as starting from 0.0f (0.0f + a*w == a*w for all non-negative a and w). */
void aidoku_cover_weighted_rows_init_strided(float *restrict out, const uint8_t *restrict src,
                                             size_t width, size_t stride,
                                             const float *restrict weights, size_t taps) {
    if (taps == 0) {
        for (size_t x = 0; x < width; ++x) out[x] = 0.0f;
        return;
    }
    size_t x = 0;
    const float w0 = weights[0];
    for (; width - x >= 8; x += 8) {
        uint16x8_t u0 = vmovl_u8(vld1_u8(src + x));
        float32x4_t lo = vmulq_n_f32(vcvtq_f32_u32(vmovl_u16(vget_low_u16(u0))), w0);
        float32x4_t hi = vmulq_n_f32(vcvtq_f32_u32(vmovl_u16(vget_high_u16(u0))), w0);
        for (size_t t = 1; t < taps; ++t) {
            uint16x8_t u = vmovl_u8(vld1_u8(src + t * stride + x));
            float32x4_t a = vcvtq_f32_u32(vmovl_u16(vget_low_u16(u)));
            float32x4_t b = vcvtq_f32_u32(vmovl_u16(vget_high_u16(u)));
            lo = vaddq_f32(lo, vmulq_n_f32(a, weights[t]));
            hi = vaddq_f32(hi, vmulq_n_f32(b, weights[t]));
        }
        vst1q_f32(out + x, lo);
        vst1q_f32(out + x + 4, hi);
    }
    for (; x < width; ++x) {
        float sum = (float)src[x] * w0;
        for (size_t t = 1; t < taps; ++t) sum += (float)src[t * stride + x] * weights[t];
        out[x] = sum;
    }
}

void aidoku_cover_weighted_rows_init(float *restrict out, const uint8_t *restrict src,
                                     size_t width, const float *restrict weights, size_t taps) {
    aidoku_cover_weighted_rows_init_strided(out, src, width, width, weights, taps);
}

/* Bit-exact 4-wide NEON match for Rust's reader_raster::nearest_u8 across all 2^32 f32 values. */
static inline uint32x4_t neon_nearest_u8_4(float32x4_t v) {
    uint32x4_t bits = vreinterpretq_u32_f32(v);
    uint32x4_t is_zero = vorrq_u32(
        vcltq_u32(bits, vdupq_n_u32(0x3f000000u)),
        vcgtq_u32(bits, vdupq_n_u32(0x7f800000u))
    );
    uint32x4_t is_max = vcgeq_u32(bits, vdupq_n_u32(0x437f0000u));
    int32x4_t shift = vsubq_s32(vdupq_n_s32(150), vreinterpretq_s32_u32(vshrq_n_u32(bits, 23)));
    shift = vminq_s32(vmaxq_s32(shift, vdupq_n_s32(1)), vdupq_n_s32(24));
    uint32x4_t sig = vorrq_u32(vandq_u32(bits, vdupq_n_u32(0x007fffffu)),
                               vdupq_n_u32(0x00800000u));
    uint32x4_t half_ulp = vshlq_u32(vdupq_n_u32(1u), vsubq_s32(shift, vdupq_n_s32(1)));
    uint32x4_t rounded = vshlq_u32(vaddq_u32(sig, half_ulp), vnegq_s32(shift));
    rounded = vbslq_u32(is_max, vdupq_n_u32(255u), rounded);
    return vbslq_u32(is_zero, vdupq_n_u32(0u), rounded);
}

static inline uint8_t scalar_nearest_u8(float value) {
    uint32_t bits;
    __builtin_memcpy(&bits, &value, sizeof(bits));
    if (bits < 0x3f000000u || bits > 0x7f800000u) return 0;
    if (bits >= 0x437f0000u) return 255;
    uint32_t shift = 150u - (bits >> 23);
    uint32_t sig = (bits & 0x007fffffu) | 0x00800000u;
    return (uint8_t)((sig + (1u << (shift - 1u))) >> shift);
}

static inline uint32x4_t horiz_tri2_4(
    const float *restrict row,
    const uint32_t *restrict first,
    const float *restrict w0,
    const float *restrict w1
) {
    float32x2_t ab0 = vld1_f32(row + first[0]);
    float32x2_t ab1 = vld1_f32(row + first[1]);
    float32x2_t ab2 = vld1_f32(row + first[2]);
    float32x2_t ab3 = vld1_f32(row + first[3]);
    float32x2x2_t t01 = vtrn_f32(ab0, ab1);
    float32x2x2_t t23 = vtrn_f32(ab2, ab3);
    float32x4_t s0 = vcombine_f32(t01.val[0], t23.val[0]);
    float32x4_t s1 = vcombine_f32(t01.val[1], t23.val[1]);
    float32x4_t acc = vmulq_f32(s0, vld1q_f32(w0));
    acc = vaddq_f32(acc, vmulq_f32(s1, vld1q_f32(w1)));
    return neon_nearest_u8_4(acc);
}

static inline uint32x4_t horiz_tri3_4(
    const float *restrict row,
    const uint32_t *restrict first,
    const float *restrict w0,
    const float *restrict w1,
    const float *restrict w2
) {
    const float *p0 = row + first[0];
    const float *p1 = row + first[1];
    const float *p2 = row + first[2];
    const float *p3 = row + first[3];
    float32x2_t ab0 = vld1_f32(p0);
    float32x2_t ab1 = vld1_f32(p1);
    float32x2_t ab2 = vld1_f32(p2);
    float32x2_t ab3 = vld1_f32(p3);
    float32x2x2_t t01 = vtrn_f32(ab0, ab1);
    float32x2x2_t t23 = vtrn_f32(ab2, ab3);
    float32x4_t s0 = vcombine_f32(t01.val[0], t23.val[0]);
    float32x4_t s1 = vcombine_f32(t01.val[1], t23.val[1]);
    float32x4_t s2 = vdupq_n_f32(0.0f);
    s2 = vld1q_lane_f32(p0 + 2, s2, 0);
    s2 = vld1q_lane_f32(p1 + 2, s2, 1);
    s2 = vld1q_lane_f32(p2 + 2, s2, 2);
    s2 = vld1q_lane_f32(p3 + 2, s2, 3);
    float32x4_t acc = vmulq_f32(s0, vld1q_f32(w0));
    acc = vaddq_f32(acc, vmulq_f32(s1, vld1q_f32(w1)));
    acc = vaddq_f32(acc, vmulq_f32(s2, vld1q_f32(w2)));
    return neon_nearest_u8_4(acc);
}

/* 8-wide NEON horizontal 1..2-tap triangle pass + bit-exact nearest_u8 + optional
 * L1-hot fused 8-phase contrast/Bayer LUT. Chunk start `x_offset` must be a
 * multiple of 8 so luts[0..8] match x & 7. */
void aidoku_reader_horiz_triangle2_lut8(
    uint8_t *restrict out,
    const float *restrict row,
    const uint32_t *restrict first,
    const float *restrict w0,
    const float *restrict w1,
    size_t count,
    const uint8_t *const *luts
) {
    size_t x = 0;
    if (luts != NULL) {
        const uint8_t *t0 = luts[0], *t1 = luts[1], *t2 = luts[2], *t3 = luts[3];
        const uint8_t *t4 = luts[4], *t5 = luts[5], *t6 = luts[6], *t7 = luts[7];
        for (; count - x >= 8; x += 8) {
            uint32x4_t q0 = horiz_tri2_4(row, first + x, w0 + x, w1 + x);
            uint32x4_t q1 = horiz_tri2_4(row, first + x + 4, w0 + x + 4, w1 + x + 4);
            out[x + 0] = t0[vgetq_lane_u32(q0, 0)];
            out[x + 1] = t1[vgetq_lane_u32(q0, 1)];
            out[x + 2] = t2[vgetq_lane_u32(q0, 2)];
            out[x + 3] = t3[vgetq_lane_u32(q0, 3)];
            out[x + 4] = t4[vgetq_lane_u32(q1, 0)];
            out[x + 5] = t5[vgetq_lane_u32(q1, 1)];
            out[x + 6] = t6[vgetq_lane_u32(q1, 2)];
            out[x + 7] = t7[vgetq_lane_u32(q1, 3)];
        }
        for (; x < count; ++x) {
            const float *p = row + first[x];
            float acc = (0.0f + p[0] * w0[x]) + p[1] * w1[x];
            out[x] = luts[x & 7u][scalar_nearest_u8(acc)];
        }
    } else {
        for (; count - x >= 8; x += 8) {
            uint32x4_t q0 = horiz_tri2_4(row, first + x, w0 + x, w1 + x);
            uint32x4_t q1 = horiz_tri2_4(row, first + x + 4, w0 + x + 4, w1 + x + 4);
            uint16x8_t n16 = vcombine_u16(vmovn_u32(q0), vmovn_u32(q1));
            vst1_u8(out + x, vmovn_u16(n16));
        }
        for (; x < count; ++x) {
            const float *p = row + first[x];
            float acc = (0.0f + p[0] * w0[x]) + p[1] * w1[x];
            out[x] = scalar_nearest_u8(acc);
        }
    }
}

/* 8-wide NEON horizontal 1..3-tap triangle pass + bit-exact nearest_u8 + optional
 * L1-hot fused 8-phase contrast/Bayer LUT. Caller pads `row` with 2 trailing 0.0f
 * elements and sets unused weights w1/w2 to 0.0f. */
void aidoku_reader_horiz_triangle3_lut8(
    uint8_t *restrict out,
    const float *restrict row,
    const uint32_t *restrict first,
    const float *restrict w0,
    const float *restrict w1,
    const float *restrict w2,
    size_t count,
    const uint8_t *const *luts
) {
    size_t x = 0;
    if (luts != NULL) {
        const uint8_t *t0 = luts[0], *t1 = luts[1], *t2 = luts[2], *t3 = luts[3];
        const uint8_t *t4 = luts[4], *t5 = luts[5], *t6 = luts[6], *t7 = luts[7];
        for (; count - x >= 8; x += 8) {
            uint32x4_t q0 = horiz_tri3_4(row, first + x, w0 + x, w1 + x, w2 + x);
            uint32x4_t q1 = horiz_tri3_4(row, first + x + 4, w0 + x + 4, w1 + x + 4, w2 + x + 4);
            out[x + 0] = t0[vgetq_lane_u32(q0, 0)];
            out[x + 1] = t1[vgetq_lane_u32(q0, 1)];
            out[x + 2] = t2[vgetq_lane_u32(q0, 2)];
            out[x + 3] = t3[vgetq_lane_u32(q0, 3)];
            out[x + 4] = t4[vgetq_lane_u32(q1, 0)];
            out[x + 5] = t5[vgetq_lane_u32(q1, 1)];
            out[x + 6] = t6[vgetq_lane_u32(q1, 2)];
            out[x + 7] = t7[vgetq_lane_u32(q1, 3)];
        }
        for (; x < count; ++x) {
            const float *p = row + first[x];
            float acc = (0.0f + p[0] * w0[x]) + p[1] * w1[x];
            acc = acc + p[2] * w2[x];
            out[x] = luts[x & 7u][scalar_nearest_u8(acc)];
        }
    } else {
        for (; count - x >= 8; x += 8) {
            uint32x4_t q0 = horiz_tri3_4(row, first + x, w0 + x, w1 + x, w2 + x);
            uint32x4_t q1 = horiz_tri3_4(row, first + x + 4, w0 + x + 4, w1 + x + 4, w2 + x + 4);
            uint16x8_t n16 = vcombine_u16(vmovn_u32(q0), vmovn_u32(q1));
            vst1_u8(out + x, vmovn_u16(n16));
        }
        for (; x < count; ++x) {
            const float *p = row + first[x];
            float acc = (0.0f + p[0] * w0[x]) + p[1] * w1[x];
            acc = acc + p[2] * w2[x];
            out[x] = scalar_nearest_u8(acc);
        }
    }
}

/* 16-byte NEON row scanners for white-border detection (returns `len` when none < threshold). */
size_t aidoku_find_first_below(const uint8_t *row, size_t len, uint8_t threshold) {
    size_t x = 0;
    uint8x16_t vth = vdupq_n_u8(threshold);
    for (; len - x >= 16; x += 16) {
        uint8x16_t cmp = vcltq_u8(vld1q_u8(row + x), vth);
        uint64x2_t m = vreinterpretq_u64_u8(cmp);
        if ((vgetq_lane_u64(m, 0) | vgetq_lane_u64(m, 1)) != 0) {
            for (size_t i = 0; i < 16; ++i) {
                if (row[x + i] < threshold) return x + i;
            }
        }
    }
    for (; x < len; ++x) {
        if (row[x] < threshold) return x;
    }
    return len;
}

size_t aidoku_find_last_below(const uint8_t *row, size_t len, uint8_t threshold) {
    size_t x = len;
    uint8x16_t vth = vdupq_n_u8(threshold);
    while (x >= 16) {
        x -= 16;
        uint8x16_t cmp = vcltq_u8(vld1q_u8(row + x), vth);
        uint64x2_t m = vreinterpretq_u64_u8(cmp);
        if ((vgetq_lane_u64(m, 0) | vgetq_lane_u64(m, 1)) != 0) {
            for (size_t i = 16; i > 0; --i) {
                if (row[x + i - 1] < threshold) return x + i - 1;
            }
        }
    }
    while (x > 0) {
        --x;
        if (row[x] < threshold) return x;
    }
    return len;
}

/* Fast Gray8 -> RGB8 replication using NEON 3-way interleave store (16 px / 48 B per iter). */
void aidoku_gray8_to_rgb8(uint8_t *restrict dst, const uint8_t *restrict src, size_t count) {
    size_t x = 0;
    for (; count - x >= 16; x += 16) {
        uint8x16_t g = vld1q_u8(src + x);
        uint8x16x3_t rgb = {{ g, g, g }};
        vst3q_u8(dst + 3 * x, rgb);
    }
    for (; x < count; ++x) {
        uint8_t g = src[x];
        dst[3 * x + 0] = g;
        dst[3 * x + 1] = g;
        dst[3 * x + 2] = g;
    }
}
