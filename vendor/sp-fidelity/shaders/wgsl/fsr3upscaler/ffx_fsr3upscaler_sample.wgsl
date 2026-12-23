// This file is part of the FidelityFX SDK.
//
// Copyright (C) 2024 Advanced Micro Devices, Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files(the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and /or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions :
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

// WGSL port of ffx_fsr3upscaler_sample.h. Overloads carry parameter-type suffixes (see
// ffx_core.wgsl). The Declare* macros at the end generate functions from a
// load callback; WGSL has no macros, so the headers that invoke them expand
// them by hand from the templates quoted there.

#ifndef FFX_FSR3UPSCALER_SAMPLE_H
#define FFX_FSR3UPSCALER_SAMPLE_H

// suppress warnings
// #pragma warning(disable: 4008): HLSL only.

struct FetchedBilinearSamples {

    fColor00: FfxFloat32x4,
    fColor10: FfxFloat32x4,

    fColor01: FfxFloat32x4,
    fColor11: FfxFloat32x4,
}

// The history texture is RGBA16F. Keep unmodified taps in their native
// precision where available. All filter arithmetic is FP32 (SDK-P44).
struct FetchedBicubicSamples {

    fColor00: FFX_MIN16_F4,
    fColor10: FFX_MIN16_F4,
    fColor20: FFX_MIN16_F4,
    fColor30: FFX_MIN16_F4,

    fColor01: FFX_MIN16_F4,
    fColor11: FFX_MIN16_F4,
    fColor21: FFX_MIN16_F4,
    fColor31: FFX_MIN16_F4,

    fColor02: FFX_MIN16_F4,
    fColor12: FFX_MIN16_F4,
    fColor22: FFX_MIN16_F4,
    fColor32: FFX_MIN16_F4,

    fColor03: FFX_MIN16_F4,
    fColor13: FFX_MIN16_F4,
    fColor23: FFX_MIN16_F4,
    fColor33: FFX_MIN16_F4,
}

#if FFX_HALF
struct FetchedBilinearSamplesMin16 {

    fColor00: FFX_MIN16_F4,
    fColor10: FFX_MIN16_F4,

    fColor01: FFX_MIN16_F4,
    fColor11: FFX_MIN16_F4,
}

#else //FFX_HALF
alias FetchedBilinearSamplesMin16 = FetchedBilinearSamples;
#endif //FFX_HALF

fn Linear_f32x4_f32x4_f32(A: FfxFloat32x4, B: FfxFloat32x4, t: FfxFloat32) -> FfxFloat32x4
{
    return A + (B - A) * t;
}

fn Bilinear_FetchedBilinearSamples_f32x2(BilinearSamples: FetchedBilinearSamples, fPxFrac: FfxFloat32x2) -> FfxFloat32x4
{
    let fColorX0: FfxFloat32x4 = Linear_f32x4_f32x4_f32(BilinearSamples.fColor00, BilinearSamples.fColor10, fPxFrac.x);
    let fColorX1: FfxFloat32x4 = Linear_f32x4_f32x4_f32(BilinearSamples.fColor01, BilinearSamples.fColor11, fPxFrac.x);
    let fColorXY: FfxFloat32x4 = Linear_f32x4_f32x4_f32(fColorX0, fColorX1, fPxFrac.y);
    return fColorXY;
}

#if FFX_HALF
fn Linear_f16x4_f16x4_f16(A: FFX_MIN16_F4, B: FFX_MIN16_F4, t: FFX_MIN16_F) -> FFX_MIN16_F4
{
    return A + (B - A) * t;
}

fn Bilinear_FetchedBilinearSamplesMin16_f16x2(BilinearSamples: FetchedBilinearSamplesMin16, fPxFrac: FFX_MIN16_F2) -> FFX_MIN16_F4
{
    let fColorX0: FFX_MIN16_F4 = Linear_f16x4_f16x4_f16(BilinearSamples.fColor00, BilinearSamples.fColor10, fPxFrac.x);
    let fColorX1: FFX_MIN16_F4 = Linear_f16x4_f16x4_f16(BilinearSamples.fColor01, BilinearSamples.fColor11, fPxFrac.x);
    let fColorXY: FFX_MIN16_F4 = Linear_f16x4_f16x4_f16(fColorX0, fColorX1, fPxFrac.y);
    return fColorXY;
}
#endif

fn Lanczos2NoClamp(x: FfxFloat32) -> FfxFloat32
{
    let PI: FfxFloat32 = 3.141592653589793f; // TODO: share SDK constants
    return select((sin(PI * x) / (PI * x)) * (sin(0.5f * PI * x) / (0.5f * PI * x)), 1.f, abs(x) < FSR3UPSCALER_EPSILON);
}

fn Lanczos2_f32(x_: FfxFloat32) -> FfxFloat32
{
    var x: FfxFloat32 = x_;
    x = ffxMin_f32_f32(abs(x), 2.0f);
    return Lanczos2NoClamp(x);
}

#if FFX_HALF

fn Lanczos2_f16(x_: FFX_MIN16_F) -> FFX_MIN16_F
{
    var x: FFX_MIN16_F = x_;
    x = ffxMin_f16_f16(abs(x), FFX_MIN16_F(2.0f));
    return FFX_MIN16_F(Lanczos2NoClamp(FfxFloat32(x)));
}
#endif //FFX_HALF

// FSR1 lanczos approximation. Input is x*x and must be <= 4.
fn Lanczos2ApproxSqNoClamp_f32(x2: FfxFloat32) -> FfxFloat32
{
    let a: FfxFloat32 = (2.0f / 5.0f) * x2 - 1;
    let b: FfxFloat32 = (1.0f / 4.0f) * x2 - 1;
    return ((25.0f / 16.0f) * a * a - (25.0f / 16.0f - 1)) * (b * b);
}

#if FFX_HALF
fn Lanczos2ApproxSqNoClamp_f16(x2: FFX_MIN16_F) -> FFX_MIN16_F
{
    let a: FFX_MIN16_F = FFX_MIN16_F(2.0f / 5.0f) * x2 - FFX_MIN16_F(1);
    let b: FFX_MIN16_F = FFX_MIN16_F(1.0f / 4.0f) * x2 - FFX_MIN16_F(1);
    return (FFX_MIN16_F(25.0f / 16.0f) * a * a - FFX_MIN16_F(25.0f / 16.0f - 1)) * (b * b);
}

// PairedLanczos2ApproxSqNoClamp: Xbox only (__XBOX_SCARLETT), never compiled
// here.

#endif //FFX_HALF

fn Lanczos2ApproxSq_f32(x2_: FfxFloat32) -> FfxFloat32
{
    var x2: FfxFloat32 = x2_;
    x2 = ffxMin_f32_f32(x2, 4.0f);
    return Lanczos2ApproxSqNoClamp_f32(x2);
}

#if FFX_HALF
fn Lanczos2ApproxSq_f16(x2_: FFX_MIN16_F) -> FFX_MIN16_F
{
    var x2: FFX_MIN16_F = x2_;
    x2 = ffxMin_f16_f16(x2, FFX_MIN16_F(4.0f));
    return Lanczos2ApproxSqNoClamp_f16(x2);
}

// PairedLanczos2ApproxSq: Xbox only (__XBOX_SCARLETT), never compiled here.

#endif //FFX_HALF

fn Lanczos2ApproxNoClamp_f32(x: FfxFloat32) -> FfxFloat32
{
    return Lanczos2ApproxSqNoClamp_f32(x * x);
}

#if FFX_HALF
fn Lanczos2ApproxNoClamp_f16(x: FFX_MIN16_F) -> FFX_MIN16_F
{
    return Lanczos2ApproxSqNoClamp_f16(x * x);
}
#endif //FFX_HALF

fn Lanczos2Approx_f32(x: FfxFloat32) -> FfxFloat32
{
    return Lanczos2ApproxSq_f32(x * x);
}

#if FFX_HALF
fn Lanczos2Approx_f16(x: FFX_MIN16_F) -> FFX_MIN16_F
{
    return Lanczos2ApproxSq_f16(x * x);
}
#endif //FFX_HALF

fn Lanczos2_UseLUT_f32(x: FfxFloat32) -> FfxFloat32
{
    return SampleLanczos2Weight(abs(x));
}

#if FFX_HALF
fn Lanczos2_UseLUT_f16(x: FFX_MIN16_F) -> FFX_MIN16_F
{
    return FFX_MIN16_F(SampleLanczos2Weight(FfxFloat32(abs(x))));
}


#endif //FFX_HALF

// SDK-P44: reflection restricts the angle to [0, pi/4]. Evaluate the
// degree 9 and 8 Taylor series over the full interval to avoid depending
// on device sin/cos accuracy near zero or at the reflection boundary.
fn HistorySinCos(angle: FfxFloat32) -> FfxFloat32x2
{
    let a2 = angle * angle;
    let s = angle * (1.0f + a2 * (-1.0f / 6.0f + a2 * (1.0f / 120.0f + a2 * (-1.0f / 5040.0f + a2 * (1.0f / 362880.0f)))));
    let c = 1.0f + a2 * (-0.5f + a2 * (1.0f / 24.0f + a2 * (-1.0f / 720.0f + a2 * (1.0f / 40320.0f))));
    return FfxFloat32x2(s, c);
}

fn ReferenceWeights(fraction: FfxFloat32) -> FfxFloat32x4
{
    let t = min(fraction, 1.0f - fraction);
    const HALF_PI = 1.5707963267948966;
    let sc = HistorySinCos(HALF_PI * t);
    let s = sc.x;
    let c = sc.y;
    let d = FfxFloat32x4(1.0f + t, t, 1.0f - t, 2.0f - t);
    let factor = (1.0 / (HALF_PI * HALF_PI)) * s * c;
    var w = FfxFloat32x4(-c, s, c, -s) * factor / max(d * d, FfxFloat32x4(FSR3UPSCALER_FP32_MIN));
    w.y = select(w.y, 1.0f, t < FSR3UPSCALER_EPSILON);
    return select(w, w.wzyx, fraction > 0.5f);
}

fn HistoryWeights_f32(t: FfxFloat32) -> FfxFloat32x4
{
#if FFX_FSR3UPSCALER_OPTION_REPROJECT_USE_LANCZOS_TYPE == 1
    return FfxFloat32x4(Lanczos2_UseLUT_f32(FfxFloat32(-1) - t), Lanczos2_UseLUT_f32(-t),
        Lanczos2_UseLUT_f32(FfxFloat32(1) - t), Lanczos2_UseLUT_f32(FfxFloat32(2) - t));
#elif FFX_FSR3UPSCALER_OPTION_REPROJECT_USE_LANCZOS_TYPE == 2
    return FfxFloat32x4(Lanczos2ApproxNoClamp_f32(FfxFloat32(-1) - t), Lanczos2ApproxNoClamp_f32(-t),
        Lanczos2ApproxNoClamp_f32(FfxFloat32(1) - t), Lanczos2ApproxNoClamp_f32(FfxFloat32(2) - t));
#else
    return ReferenceWeights(t);
#endif
}

fn NormalizedHistoryWeights(t: FfxFloat32) -> FfxFloat32x4
{
    let w = HistoryWeights_f32(t);
    let sum = w.x + w.y + w.z + w.w;
    if (sum <= 0.0f) {
        return select(FfxFloat32x4(0, 1, 0, 0), FfxFloat32x4(0, 0, 1, 0), t > 0.5f);
    }
    return w / sum;
}

fn FilterHistoryRow(a: FFX_MIN16_F4, b: FFX_MIN16_F4, c: FFX_MIN16_F4, d: FFX_MIN16_F4, w: FfxFloat32x4) -> FfxFloat32x4
{
    return w.x * FfxFloat32x4(a) + w.y * FfxFloat32x4(b) + w.z * FfxFloat32x4(c) + w.w * FfxFloat32x4(d);
}

fn Lanczos2_FetchedBicubicSamples_f32x2(Samples: FetchedBicubicSamples, fPxFrac: FfxFloat32x2) -> FfxFloat32x4
{
    let x = NormalizedHistoryWeights(fPxFrac.x);
    let y = NormalizedHistoryWeights(fPxFrac.y);
    let row0 = FilterHistoryRow(Samples.fColor00, Samples.fColor10, Samples.fColor20, Samples.fColor30, x);
    let row1 = FilterHistoryRow(Samples.fColor01, Samples.fColor11, Samples.fColor21, Samples.fColor31, x);
    let row2 = FilterHistoryRow(Samples.fColor02, Samples.fColor12, Samples.fColor22, Samples.fColor32, x);
    let row3 = FilterHistoryRow(Samples.fColor03, Samples.fColor13, Samples.fColor23, Samples.fColor33, x);
    let color = y.x * row0 + y.y * row1 + y.z * row2 + y.w * row3;

    // Dering against the central 2x2 footprint.
    let lo = min(min(Samples.fColor11, Samples.fColor21), min(Samples.fColor12, Samples.fColor22));
    let hi = max(max(Samples.fColor11, Samples.fColor21), max(Samples.fColor12, Samples.fColor22));
    return clamp(color, FfxFloat32x4(lo), FfxFloat32x4(hi));
}

// SDK-P41: the outermost texels are valid history, even for a 1x1 viewport.
fn ClampCoord_i32x2_i32x2_i32x2(iPxSample: FfxInt32x2, iPxOffset: FfxInt32x2, iTextureSize: FfxInt32x2) -> FfxInt32x2
{
    var result: FfxInt32x2 = iPxSample + iPxOffset;
    result.x = max(FfxInt32(0), min(result.x, iTextureSize.x - FfxInt32(1)));
    result.y = max(FfxInt32(0), min(result.y, iTextureSize.y - FfxInt32(1)));
    return result;
}
#if FFX_HALF
fn ClampCoord_i16x2_i16x2_i16x2(iPxSample: FFX_MIN16_I2, iPxOffset: FFX_MIN16_I2, iTextureSize: FFX_MIN16_I2) -> FFX_MIN16_I2
{
    var result: FFX_MIN16_I2 = iPxSample + iPxOffset;
    result.x = max(FFX_MIN16_I(0), min(result.x, iTextureSize.x - FFX_MIN16_I(1)));
    result.y = max(FFX_MIN16_I(0), min(result.y, iTextureSize.y - FFX_MIN16_I(1)));
    return result;
}
#endif //FFX_HALF

// WGSL: the SDK's function-generating macros have no WGSL form. A header that
// invokes one writes out the generated function, named as the invocation
// names it, with the WGSL names of the macro arguments:
//
// DeclareCustomFetchBicubicSamplesWithType(SampleType, TextureType, AddrType, Name, LoadTexture)
//     SampleType Name(AddrType iPxSample, AddrType iTextureSize): each of the
//     16 fColorXY members, X and Y in -1..+2 in the declaration order above, is
//     TextureType(LoadTexture(ClampCoord(iPxSample, AddrType(X, Y), iTextureSize))).
// DeclareCustomFetchBicubicSamples(Name, LoadTexture): SampleType
//     FetchedBicubicSamples, TextureType FFX_MIN16_F4, AddrType FfxInt32x2.
// DeclareCustomFetchBilinearSamplesWithType(SampleType, TextureType, AddrType, Name, LoadTexture)
//     As above with fColor00, fColor10, fColor01 and fColor11 at offsets
//     (+0, +0), (+1, +0), (+0, +1) and (+1, +1).
// DeclareCustomFetchBilinearSamples(Name, LoadTexture) and
// DeclareCustomFetchBilinearSamplesMin16(Name, LoadTexture): as the bicubic ones.
// Both history precisions share DeclareCustomTextureSample with SDK-P41.
// HistoryWeights selects the SDK's reference, LUT or polynomial filter.

#endif //!defined( FFX_FSR3UPSCALER_SAMPLE_H )
