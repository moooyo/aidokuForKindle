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

/* Fixed-point Q8 (sum == 256) strided vertical accumulation:
 * 16 pixels per iteration in u16 (max sum = 255 * 256 = 65280 <= 65535, overflow-free).
 * Caller guarantees sum(weights[0..taps]) == 256 and each weight in 0..=256. */
void aidoku_reader_vert_q8_strided(
    uint16_t *restrict out,
    const uint8_t *restrict src,
    size_t width,
    size_t stride,
    const uint16_t *restrict weights,
    size_t taps
) {
    if (taps == 0) {
        for (size_t x = 0; x < width; ++x) out[x] = 0;
        return;
    }
    /* Fast path when a single tap holds weight 256 (all others are 0). */
    for (size_t t = 0; t < taps; ++t) {
        if (weights[t] == 256u) {
            const uint8_t *row = src + t * stride;
            size_t x = 0;
            for (; width - x >= 16; x += 16) {
                uint8x16_t s = vld1q_u8(row + x);
                vst1q_u16(out + x, vshll_n_u8(vget_low_u8(s), 8));
                vst1q_u16(out + x + 8, vshll_n_u8(vget_high_u8(s), 8));
            }
            for (; x < width; ++x) out[x] = (uint16_t)row[x] << 8;
            return;
        }
    }
    /* Every weight is strictly in 0..=255 here. */
    size_t x = 0;
    uint8x8_t vw0 = vdup_n_u8((uint8_t)weights[0]);
    for (; width - x >= 16; x += 16) {
        uint8x16_t s0 = vld1q_u8(src + x);
        uint16x8_t lo = vmull_u8(vget_low_u8(s0), vw0);
        uint16x8_t hi = vmull_u8(vget_high_u8(s0), vw0);
        for (size_t t = 1; t < taps; ++t) {
            uint16_t wt = weights[t];
            if (wt == 0) continue;
            uint8x8_t vwt = vdup_n_u8((uint8_t)wt);
            uint8x16_t st = vld1q_u8(src + t * stride + x);
            lo = vmlal_u8(lo, vget_low_u8(st), vwt);
            hi = vmlal_u8(hi, vget_high_u8(st), vwt);
        }
        vst1q_u16(out + x, lo);
        vst1q_u16(out + x + 8, hi);
    }
    for (; x < width; ++x) {
        uint32_t sum = 0;
        for (size_t t = 0; t < taps; ++t) sum += (uint32_t)src[t * stride + x] * (uint32_t)weights[t];
        out[x] = (uint16_t)sum;
    }
}

static inline uint16x4_t horiz_q8_tri2_4(
    const uint16_t *restrict row,
    const uint32_t *restrict first,
    const uint16_t *restrict w0,
    const uint16_t *restrict w1
) {
    uint32_t p0, p1, p2, p3;
    __builtin_memcpy(&p0, row + first[0], 4);
    __builtin_memcpy(&p1, row + first[1], 4);
    __builtin_memcpy(&p2, row + first[2], 4);
    __builtin_memcpy(&p3, row + first[3], 4);
    uint16x4_t lo = vreinterpret_u16_u32(vset_lane_u32(p1, vdup_n_u32(p0), 1));
    uint16x4_t hi = vreinterpret_u16_u32(vset_lane_u32(p3, vdup_n_u32(p2), 1));
    uint16x4x2_t deint = vuzp_u16(lo, hi);
    uint32x4_t acc = vmull_u16(deint.val[0], vld1_u16(w0));
    acc = vmlal_u16(acc, deint.val[1], vld1_u16(w1));
    return vrshrn_n_u32(acc, 16);
}

static inline uint16x4_t horiz_q8_tri3_4(
    const uint16_t *restrict row,
    const uint32_t *restrict first,
    const uint16_t *restrict w0,
    const uint16_t *restrict w1,
    const uint16_t *restrict w2
) {
    uint32_t f0 = first[0], f1 = first[1], f2 = first[2], f3 = first[3];
    uint32_t p0, p1, p2, p3;
    __builtin_memcpy(&p0, row + f0, 4);
    __builtin_memcpy(&p1, row + f1, 4);
    __builtin_memcpy(&p2, row + f2, 4);
    __builtin_memcpy(&p3, row + f3, 4);
    uint16x4_t lo = vreinterpret_u16_u32(vset_lane_u32(p1, vdup_n_u32(p0), 1));
    uint16x4_t hi = vreinterpret_u16_u32(vset_lane_u32(p3, vdup_n_u32(p2), 1));
    uint16x4x2_t deint = vuzp_u16(lo, hi);
    uint16x4_t s2 = vdup_n_u16(0);
    s2 = vset_lane_u16(row[f0 + 2], s2, 0);
    s2 = vset_lane_u16(row[f1 + 2], s2, 1);
    s2 = vset_lane_u16(row[f2 + 2], s2, 2);
    s2 = vset_lane_u16(row[f3 + 2], s2, 3);
    uint32x4_t acc = vmull_u16(deint.val[0], vld1_u16(w0));
    acc = vmlal_u16(acc, deint.val[1], vld1_u16(w1));
    acc = vmlal_u16(acc, s2, vld1_u16(w2));
    return vrshrn_n_u32(acc, 16);
}

/* 8-wide fixed-point Q8 horizontal 1..2-tap Triangle + optional 8-phase Bayer/contrast LUT. */
void aidoku_reader_horiz_q8_tri2_lut8(
    uint8_t *restrict out,
    const uint16_t *restrict row,
    const uint32_t *restrict first,
    const uint16_t *restrict w0,
    const uint16_t *restrict w1,
    size_t count,
    const uint8_t *const *luts
) {
    size_t x = 0;
    if (luts != NULL) {
        const uint8_t *t0 = luts[0], *t1 = luts[1], *t2 = luts[2], *t3 = luts[3];
        const uint8_t *t4 = luts[4], *t5 = luts[5], *t6 = luts[6], *t7 = luts[7];
        for (; count - x >= 8; x += 8) {
            uint16x4_t q0 = horiz_q8_tri2_4(row, first + x, w0 + x, w1 + x);
            uint16x4_t q1 = horiz_q8_tri2_4(row, first + x + 4, w0 + x + 4, w1 + x + 4);
            out[x + 0] = t0[vget_lane_u16(q0, 0)];
            out[x + 1] = t1[vget_lane_u16(q0, 1)];
            out[x + 2] = t2[vget_lane_u16(q0, 2)];
            out[x + 3] = t3[vget_lane_u16(q0, 3)];
            out[x + 4] = t4[vget_lane_u16(q1, 0)];
            out[x + 5] = t5[vget_lane_u16(q1, 1)];
            out[x + 6] = t6[vget_lane_u16(q1, 2)];
            out[x + 7] = t7[vget_lane_u16(q1, 3)];
        }
        for (; x < count; ++x) {
            const uint16_t *p = row + first[x];
            uint32_t acc = (uint32_t)p[0] * (uint32_t)w0[x] + (uint32_t)p[1] * (uint32_t)w1[x];
            out[x] = luts[x & 7u][(acc + 32768u) >> 16];
        }
    } else {
        for (; count - x >= 8; x += 8) {
            uint16x4_t q0 = horiz_q8_tri2_4(row, first + x, w0 + x, w1 + x);
            uint16x4_t q1 = horiz_q8_tri2_4(row, first + x + 4, w0 + x + 4, w1 + x + 4);
            vst1_u8(out + x, vmovn_u16(vcombine_u16(q0, q1)));
        }
        for (; x < count; ++x) {
            const uint16_t *p = row + first[x];
            uint32_t acc = (uint32_t)p[0] * (uint32_t)w0[x] + (uint32_t)p[1] * (uint32_t)w1[x];
            out[x] = (uint8_t)((acc + 32768u) >> 16);
        }
    }
}

/* 8-wide fixed-point Q8 horizontal 1..3-tap Triangle + optional 8-phase Bayer/contrast LUT. */
void aidoku_reader_horiz_q8_tri3_lut8(
    uint8_t *restrict out,
    const uint16_t *restrict row,
    const uint32_t *restrict first,
    const uint16_t *restrict w0,
    const uint16_t *restrict w1,
    const uint16_t *restrict w2,
    size_t count,
    const uint8_t *const *luts
) {
    size_t x = 0;
    if (luts != NULL) {
        const uint8_t *t0 = luts[0], *t1 = luts[1], *t2 = luts[2], *t3 = luts[3];
        const uint8_t *t4 = luts[4], *t5 = luts[5], *t6 = luts[6], *t7 = luts[7];
        for (; count - x >= 8; x += 8) {
            uint16x4_t q0 = horiz_q8_tri3_4(row, first + x, w0 + x, w1 + x, w2 + x);
            uint16x4_t q1 = horiz_q8_tri3_4(row, first + x + 4, w0 + x + 4, w1 + x + 4, w2 + x + 4);
            out[x + 0] = t0[vget_lane_u16(q0, 0)];
            out[x + 1] = t1[vget_lane_u16(q0, 1)];
            out[x + 2] = t2[vget_lane_u16(q0, 2)];
            out[x + 3] = t3[vget_lane_u16(q0, 3)];
            out[x + 4] = t4[vget_lane_u16(q1, 0)];
            out[x + 5] = t5[vget_lane_u16(q1, 1)];
            out[x + 6] = t6[vget_lane_u16(q1, 2)];
            out[x + 7] = t7[vget_lane_u16(q1, 3)];
        }
        for (; x < count; ++x) {
            const uint16_t *p = row + first[x];
            uint32_t acc = (uint32_t)p[0] * (uint32_t)w0[x]
                         + (uint32_t)p[1] * (uint32_t)w1[x]
                         + (uint32_t)p[2] * (uint32_t)w2[x];
            out[x] = luts[x & 7u][(acc + 32768u) >> 16];
        }
    } else {
        for (; count - x >= 8; x += 8) {
            uint16x4_t q0 = horiz_q8_tri3_4(row, first + x, w0 + x, w1 + x, w2 + x);
            uint16x4_t q1 = horiz_q8_tri3_4(row, first + x + 4, w0 + x + 4, w1 + x + 4, w2 + x + 4);
            vst1_u8(out + x, vmovn_u16(vcombine_u16(q0, q1)));
        }
        for (; x < count; ++x) {
            const uint16_t *p = row + first[x];
            uint32_t acc = (uint32_t)p[0] * (uint32_t)w0[x]
                         + (uint32_t)p[1] * (uint32_t)w1[x]
                         + (uint32_t)p[2] * (uint32_t)w2[x];
            out[x] = (uint8_t)((acc + 32768u) >> 16);
        }
    }
}

static inline uint16x4_t horiz_q8_tri4_4(
    const uint16_t *restrict row,
    const uint32_t *restrict first,
    const uint16_t *restrict w0,
    const uint16_t *restrict w1,
    const uint16_t *restrict w2,
    const uint16_t *restrict w3
) {
    uint16x4_t r0 = vld1_u16(row + first[0]);
    uint16x4_t r1 = vld1_u16(row + first[1]);
    uint16x4_t r2 = vld1_u16(row + first[2]);
    uint16x4_t r3 = vld1_u16(row + first[3]);
    uint16x4x2_t t01 = vtrn_u16(r0, r1);
    uint16x4x2_t t23 = vtrn_u16(r2, r3);
    uint32x2x2_t q02 = vtrn_u32(
        vreinterpret_u32_u16(t01.val[0]),
        vreinterpret_u32_u16(t23.val[0])
    );
    uint32x2x2_t q13 = vtrn_u32(
        vreinterpret_u32_u16(t01.val[1]),
        vreinterpret_u32_u16(t23.val[1])
    );
    uint16x4_t s0 = vreinterpret_u16_u32(q02.val[0]);
    uint16x4_t s1 = vreinterpret_u16_u32(q13.val[0]);
    uint16x4_t s2 = vreinterpret_u16_u32(q02.val[1]);
    uint16x4_t s3 = vreinterpret_u16_u32(q13.val[1]);
    uint32x4_t acc = vmull_u16(s0, vld1_u16(w0));
    acc = vmlal_u16(acc, s1, vld1_u16(w1));
    acc = vmlal_u16(acc, s2, vld1_u16(w2));
    acc = vmlal_u16(acc, s3, vld1_u16(w3));
    return vrshrn_n_u32(acc, 16);
}

/* 8-wide fixed-point Q8 horizontal 1..4-tap Triangle + optional 8-phase Bayer/contrast LUT. */
void aidoku_reader_horiz_q8_tri4_lut8(
    uint8_t *restrict out,
    const uint16_t *restrict row,
    const uint32_t *restrict first,
    const uint16_t *restrict w0,
    const uint16_t *restrict w1,
    const uint16_t *restrict w2,
    const uint16_t *restrict w3,
    size_t count,
    const uint8_t *const *luts
) {
    size_t x = 0;
    if (luts != NULL) {
        const uint8_t *t0 = luts[0], *t1 = luts[1], *t2 = luts[2], *t3 = luts[3];
        const uint8_t *t4 = luts[4], *t5 = luts[5], *t6 = luts[6], *t7 = luts[7];
        for (; count - x >= 8; x += 8) {
            uint16x4_t q0 = horiz_q8_tri4_4(
                row, first + x, w0 + x, w1 + x, w2 + x, w3 + x
            );
            uint16x4_t q1 = horiz_q8_tri4_4(
                row, first + x + 4, w0 + x + 4, w1 + x + 4, w2 + x + 4, w3 + x + 4
            );
            out[x + 0] = t0[vget_lane_u16(q0, 0)];
            out[x + 1] = t1[vget_lane_u16(q0, 1)];
            out[x + 2] = t2[vget_lane_u16(q0, 2)];
            out[x + 3] = t3[vget_lane_u16(q0, 3)];
            out[x + 4] = t4[vget_lane_u16(q1, 0)];
            out[x + 5] = t5[vget_lane_u16(q1, 1)];
            out[x + 6] = t6[vget_lane_u16(q1, 2)];
            out[x + 7] = t7[vget_lane_u16(q1, 3)];
        }
        for (; x < count; ++x) {
            const uint16_t *p = row + first[x];
            uint32_t acc = (uint32_t)p[0] * (uint32_t)w0[x]
                         + (uint32_t)p[1] * (uint32_t)w1[x]
                         + (uint32_t)p[2] * (uint32_t)w2[x]
                         + (uint32_t)p[3] * (uint32_t)w3[x];
            out[x] = luts[x & 7u][(acc + 32768u) >> 16];
        }
    } else {
        for (; count - x >= 8; x += 8) {
            uint16x4_t q0 = horiz_q8_tri4_4(
                row, first + x, w0 + x, w1 + x, w2 + x, w3 + x
            );
            uint16x4_t q1 = horiz_q8_tri4_4(
                row, first + x + 4, w0 + x + 4, w1 + x + 4, w2 + x + 4, w3 + x + 4
            );
            vst1_u8(out + x, vmovn_u16(vcombine_u16(q0, q1)));
        }
        for (; x < count; ++x) {
            const uint16_t *p = row + first[x];
            uint32_t acc = (uint32_t)p[0] * (uint32_t)w0[x]
                         + (uint32_t)p[1] * (uint32_t)w1[x]
                         + (uint32_t)p[2] * (uint32_t)w2[x]
                         + (uint32_t)p[3] * (uint32_t)w3[x];
            out[x] = (uint8_t)((acc + 32768u) >> 16);
        }
    }
}

static inline uint8_t horiz_q8_general_pixel(
    const uint16_t *restrict p,
    const uint16_t *restrict w,
    size_t n
) {
    size_t t = 0;
    uint32_t acc = 0;
    if (n >= 4) {
        uint32x4_t vacc = vdupq_n_u32(0);
        for (; n - t >= 4; t += 4) {
            vacc = vmlal_u16(vacc, vld1_u16(p + t), vld1_u16(w + t));
        }
        uint32x2_t pair = vadd_u32(vget_low_u32(vacc), vget_high_u32(vacc));
        acc = vget_lane_u32(pair, 0) + vget_lane_u32(pair, 1);
    }
    for (; t < n; ++t) {
        acc += (uint32_t)p[t] * (uint32_t)w[t];
    }
    return (uint8_t)((acc + 32768u) >> 16);
}

/* Arbitrary-tap fixed-point Q8 horizontal Triangle + optional 8-phase Bayer/contrast LUT. */
void aidoku_reader_horiz_q8_general_lut8(
    uint8_t *restrict out,
    const uint16_t *restrict row,
    const uint32_t *restrict first,
    const uint32_t *restrict offset,
    const uint16_t *restrict len,
    const uint16_t *restrict weights,
    size_t count,
    const uint8_t *const *luts
) {
    if (luts != NULL) {
        for (size_t x = 0; x < count; ++x) {
            uint8_t v = horiz_q8_general_pixel(row + first[x], weights + offset[x], len[x]);
            out[x] = luts[x & 7u][v];
        }
    } else {
        for (size_t x = 0; x < count; ++x) {
            out[x] = horiz_q8_general_pixel(row + first[x], weights + offset[x], len[x]);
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

/* Fast 4-phase Bayer binary threshold Gray8 -> Gray8 (16 px per NEON vcgtq_u8).
 * Caller supplies the 4 phase-aligned thresholds for this row (each in [8, 248]).
 * vcgtq_u8 outputs 0xFF where src[x] > thresholds4[x & 3], else 0x00. */
void aidoku_bayer4_threshold_gray8(
    uint8_t *restrict dst,
    const uint8_t *restrict src,
    size_t count,
    const uint8_t thresholds4[4]
) {
    uint8_t rep[16];
    for (int i = 0; i < 16; ++i) rep[i] = thresholds4[i & 3];
    uint8x16_t vth = vld1q_u8(rep);
    size_t x = 0;
    for (; count - x >= 16; x += 16) {
        uint8x16_t px = vld1q_u8(src + x);
        vst1q_u8(dst + x, vcgtq_u8(px, vth));
    }
    for (; x < count; ++x) {
        dst[x] = src[x] > thresholds4[x & 3u] ? 255u : 0u;
    }
}

/* Fast 4-phase Bayer binary threshold Gray8 -> RGB8 (16 px per NEON iter). */
void aidoku_bayer4_threshold_rgb8(
    uint8_t *restrict dst,
    const uint8_t *restrict src,
    size_t count,
    const uint8_t thresholds4[4]
) {
    uint8_t rep[16];
    for (int i = 0; i < 16; ++i) rep[i] = thresholds4[i & 3];
    uint8x16_t vth = vld1q_u8(rep);
    size_t x = 0;
    for (; count - x >= 16; x += 16) {
        uint8x16_t px = vld1q_u8(src + x);
        uint8x16_t bin = vcgtq_u8(px, vth);
        uint8x16x3_t rgb = {{ bin, bin, bin }};
        vst3q_u8(dst + 3 * x, rgb);
    }
    for (; x < count; ++x) {
        uint8_t v = src[x] > thresholds4[x & 3u] ? 255u : 0u;
        dst[3 * x + 0] = v;
        dst[3 * x + 1] = v;
        dst[3 * x + 2] = v;
    }
}
