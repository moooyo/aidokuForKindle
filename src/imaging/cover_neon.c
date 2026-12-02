#include <arm_neon.h>
#include <stddef.h>
#include <stdint.h>

/* Lanes are adjacent output columns, never taps of the same column. The
 * caller supplies consecutive source rows and disables FP contraction. */
void aidoku_cover_weighted_rows(float *restrict out, const uint8_t *restrict src,
                               size_t width, const float *restrict weights, size_t taps) {
    if (taps == 0) return;
    size_t x = 0;
    for (; width - x >= 8; x += 8) {
        float32x4_t lo = vld1q_f32(out + x);
        float32x4_t hi = vld1q_f32(out + x + 4);
        for (size_t t = 0; t < taps; ++t) {
            uint16x8_t u = vmovl_u8(vld1_u8(src + t * width + x));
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
        for (size_t t = 0; t < taps; ++t) sum += (float)src[t * width + x] * weights[t];
        out[x] = sum;
    }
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

/* First-batch variant of aidoku_cover_weighted_rows: initializes `out` from tap 0
 * instead of requiring a prior zero-fill + load of `out`. Exact same f32 sequence
 * as starting from 0.0f (0.0f + a*w == a*w for all non-negative a and w). */
void aidoku_cover_weighted_rows_init(float *restrict out, const uint8_t *restrict src,
                                     size_t width, const float *restrict weights, size_t taps) {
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
            uint16x8_t u = vmovl_u8(vld1_u8(src + t * width + x));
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
        for (size_t t = 1; t < taps; ++t) sum += (float)src[t * width + x] * weights[t];
        out[x] = sum;
    }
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

/* 4-wide NEON horizontal 1..3-tap triangle pass + bit-exact nearest_u8 + optional
 * L1-hot fused 4-phase contrast/Bayer LUT. Caller pads `row` with 2 trailing 0.0f
 * elements and sets unused weights w1/w2 to 0.0f. Chunk start `x_offset` must be a
 * multiple of 4 so (t0, t1, t2, t3) match x & 3 = (0, 1, 2, 3). */
void aidoku_reader_horiz_triangle3_lut(
    uint8_t *restrict out,
    const float *restrict row,
    const uint32_t *restrict first,
    const float *restrict w0,
    const float *restrict w1,
    const float *restrict w2,
    size_t count,
    const uint8_t *t0,
    const uint8_t *t1,
    const uint8_t *t2,
    const uint8_t *t3
) {
    size_t x = 0;
    const int has_lut = (t0 != NULL);
    for (; count - x >= 4; x += 4) {
        const float *p0 = row + first[x + 0];
        const float *p1 = row + first[x + 1];
        const float *p2 = row + first[x + 2];
        const float *p3 = row + first[x + 3];
        float s0_arr[4] = { p0[0], p1[0], p2[0], p3[0] };
        float s1_arr[4] = { p0[1], p1[1], p2[1], p3[1] };
        float s2_arr[4] = { p0[2], p1[2], p2[2], p3[2] };
        float32x4_t acc = vmulq_f32(vld1q_f32(s0_arr), vld1q_f32(w0 + x));
        acc = vaddq_f32(acc, vmulq_f32(vld1q_f32(s1_arr), vld1q_f32(w1 + x)));
        acc = vaddq_f32(acc, vmulq_f32(vld1q_f32(s2_arr), vld1q_f32(w2 + x)));
        uint32x4_t q = neon_nearest_u8_4(acc);
        uint32_t q0 = vgetq_lane_u32(q, 0);
        uint32_t q1 = vgetq_lane_u32(q, 1);
        uint32_t q2 = vgetq_lane_u32(q, 2);
        uint32_t q3 = vgetq_lane_u32(q, 3);
        if (has_lut) {
            out[x + 0] = t0[q0];
            out[x + 1] = t1[q1];
            out[x + 2] = t2[q2];
            out[x + 3] = t3[q3];
        } else {
            out[x + 0] = (uint8_t)q0;
            out[x + 1] = (uint8_t)q1;
            out[x + 2] = (uint8_t)q2;
            out[x + 3] = (uint8_t)q3;
        }
    }
    const uint8_t *tables[4] = { t0, t1, t2, t3 };
    for (; x < count; ++x) {
        const float *p = row + first[x];
        float acc = (0.0f + p[0] * w0[x]) + p[1] * w1[x];
        acc = acc + p[2] * w2[x];
        uint8_t q = scalar_nearest_u8(acc);
        out[x] = has_lut ? tables[x & 3u][q] : q;
    }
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
