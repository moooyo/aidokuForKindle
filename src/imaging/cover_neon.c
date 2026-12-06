#include <arm_neon.h>
#include <stddef.h>
#include <stdint.h>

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
