//! Runtime x86-64 SIMD selection for hot kernels.
//!
//! Release builds target the x86-64 baseline, so the hottest loops (chunk meshing, chunk
//! packet unpacking, light propagation) are additionally compiled with AVX2/FMA/BMI2 and
//! selected at runtime when the CPU supports them (Intel Haswell 2013+, including 11th gen
//! Tiger Lake and 12th gen+ hybrid Core CPUs). Other targets and older CPUs keep the baseline
//! code; results are identical either way.

/// True when AVX2, FMA and BMI2 are available at runtime.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
pub fn avx2_fma_bmi2() -> bool {
    std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") && std::arch::is_x86_feature_detected!("bmi2")
}

/// Always false on non-x86 targets.
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
#[inline]
pub fn avx2_fma_bmi2() -> bool {
    false
}
