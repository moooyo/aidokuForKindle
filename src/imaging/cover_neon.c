#include <arm_neon.h>
#include <stddef.h>
#include <stdint.h>

#include "../../third_party/kindle-dev-kit/c/imaging_neon/kindle_imaging_neon.h"

void aidoku_cover_weighted_rows_strided(float *restrict out, const uint8_t *restrict src,
                                        size_t width, size_t stride,
                                        const float *restrict weights, size_t taps) {
    kindle_neon_weighted_rows_f32(out, src, width, stride, weights, taps);
}

void aidoku_cover_weighted_rows(float *restrict out, const uint8_t *restrict src,
                                size_t width, const float *restrict weights, size_t taps) {
    kindle_neon_weighted_rows_f32(out, src, width, width, weights, taps);
}

void aidoku_cover_rgb8_luma(uint8_t *restrict out, const uint8_t *restrict src, size_t count) {
    kindle_neon_rgb8_luma_exact(out, src, count);
}

void aidoku_reader_rgb8_luma(uint8_t *restrict out, const uint8_t *restrict src, size_t count) {
    kindle_neon_rgb8_luma_rec709(out, src, count);
}

void aidoku_cover_weighted_rows_init_strided(float *restrict out, const uint8_t *restrict src,
                                             size_t width, size_t stride,
                                             const float *restrict weights, size_t taps) {
    kindle_neon_weighted_rows_init_f32(out, src, width, stride, weights, taps);
}

void aidoku_cover_weighted_rows_init(float *restrict out, const uint8_t *restrict src,
                                     size_t width, const float *restrict weights, size_t taps) {
    kindle_neon_weighted_rows_init_f32(out, src, width, width, weights, taps);
}

void aidoku_reader_vert_q8_strided(
    uint16_t *restrict out,
    const uint8_t *restrict src,
    size_t width,
    size_t stride,
    const uint16_t *restrict weights,
    size_t taps
) {
    kindle_neon_vert_q8_strided(out, src, width, stride, weights, taps);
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

size_t aidoku_find_first_below(const uint8_t *row, size_t len, uint8_t threshold) {
    return kindle_neon_find_first_below(row, len, threshold);
}

size_t aidoku_find_last_below(const uint8_t *row, size_t len, uint8_t threshold) {
    return kindle_neon_find_last_below(row, len, threshold);
}

void aidoku_gray8_to_rgb8(uint8_t *restrict dst, const uint8_t *restrict src, size_t count) {
    kindle_neon_gray8_to_rgb8(dst, src, count);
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
