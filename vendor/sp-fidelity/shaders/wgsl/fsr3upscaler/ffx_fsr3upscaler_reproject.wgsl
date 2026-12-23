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

// WGSL port of the corresponding FidelityFX SDK 1.1.4 FSR3 upscaler source.
// Out/inout parameters use function pointers; numeric conversions are explicit.
#ifndef FFX_FSR3UPSCALER_OPTION_REPROJECT_USE_LANCZOS_TYPE
#define FFX_FSR3UPSCALER_OPTION_REPROJECT_USE_LANCZOS_TYPE 0 // Reference
#endif

fn WrapHistory(iPxSample: FfxInt32x2) -> FFX_MIN16_F4
{
    return FFX_MIN16_F4(LoadHistory(FfxUInt32x2(iPxSample)));
}

// Expanded upstream DeclareCustomFetchBicubicSamples macro.
fn FetchHistorySamples(iPxSample: FfxInt32x2, iTextureSize: FfxInt32x2) -> FetchedBicubicSamples
{
    var Samples: FetchedBicubicSamples;
    Samples.fColor00 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(-1, -1), iTextureSize));
    Samples.fColor10 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(0, -1), iTextureSize));
    Samples.fColor20 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(1, -1), iTextureSize));
    Samples.fColor30 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(2, -1), iTextureSize));
    Samples.fColor01 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(-1, 0), iTextureSize));
    Samples.fColor11 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(0, 0), iTextureSize));
    Samples.fColor21 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(1, 0), iTextureSize));
    Samples.fColor31 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(2, 0), iTextureSize));
    Samples.fColor02 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(-1, 1), iTextureSize));
    Samples.fColor12 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(0, 1), iTextureSize));
    Samples.fColor22 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(1, 1), iTextureSize));
    Samples.fColor32 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(2, 1), iTextureSize));
    Samples.fColor03 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(-1, 2), iTextureSize));
    Samples.fColor13 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(0, 2), iTextureSize));
    Samples.fColor23 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(1, 2), iTextureSize));
    Samples.fColor33 = WrapHistory(ClampCoord_i32x2_i32x2_i32x2(iPxSample, FfxInt32x2(2, 2), iTextureSize));
    return Samples;
}
fn HistorySample(fUvSample: FfxFloat32x2, iTextureSize: FfxInt32x2) -> FfxFloat32x4
{
    let fPxSample = clamp(fUvSample * FfxFloat32x2(iTextureSize) - 0.5f,
        FfxFloat32x2(0), FfxFloat32x2(iTextureSize - 1));
    let fPxFrac: FfxFloat32x2 = FfxFloat32x2(fract(fPxSample));
    let iPxSample = FfxInt32x2(floor(fPxSample));
    return FfxFloat32x4(Lanczos2_FetchedBicubicSamples_f32x2(FetchHistorySamples(iPxSample, iTextureSize), fPxFrac));
}


#if FFX_HALF
// A horizontal half result can overflow before the vertical filter and
// deringing. Narrow only the final sample, which is bounded by its taps.
fn HistorySample16(fUvSample: FfxFloat32x2, iTextureSize: FfxInt32x2) -> FFX_MIN16_F4
{
    return FFX_MIN16_F4(HistorySample(fUvSample, iTextureSize));
}
#endif

fn GetMotionVector(iPxHrPos: FfxInt32x2, fHrUv: FfxFloat32x2) -> FfxFloat32x2
{
#if FFX_FSR3UPSCALER_OPTION_LOW_RESOLUTION_MOTION_VECTORS
    var fDilatedMotionVector: FfxFloat32x2 = LoadDilatedMotionVector(FfxUInt32x2(FFX_MIN16_I2(fHrUv * FfxFloat32x2(RenderSize()))));
#else
    var fDilatedMotionVector: FfxFloat32x2 = LoadInputMotionVector(FfxUInt32x2(iPxHrPos));
#endif

    return fDilatedMotionVector;
}

fn ComputeReprojectedUVs(params: ptr<function, AccumulationPassCommonParams>)
{
    (*params).fReprojectedHrUv = (*params).fHrUv + (*params).fMotionVector;

    (*params).bIsExistingSample = IsUvInside((*params).fReprojectedHrUv);
}

fn ReprojectHistoryColor(params: AccumulationPassCommonParams, data: ptr<function, AccumulationPassData>)
{
#if FFX_HALF && FFX_FSR3UPSCALER_OPTION_REPROJECT_SAMPLERS_USE_DATA_HALF
    var fReprojectedHistory: FfxFloat32x4 = FfxFloat32x4(HistorySample16(params.fReprojectedHrUv, PreviousFrameUpscaleSize()));
#else
    var fReprojectedHistory: FfxFloat32x4 = HistorySample(params.fReprojectedHrUv, PreviousFrameUpscaleSize());
#endif

    (*data).fHistoryColor = fReprojectedHistory.rgb;
    (*data).fHistoryColor *= DeltaPreExposure();
    (*data).fHistoryColor *= Exposure();

    (*data).fHistoryColor = RGBToYCoCg_f32x3((*data).fHistoryColor);

    (*data).fLock = fReprojectedHistory.w;
}
