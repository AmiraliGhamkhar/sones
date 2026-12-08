//! Sample-format conversion to normalized `f32`.
//!
//! Every input sample type the capture stack can encounter is mapped into
//! the closed range `[-1.0, 1.0)` exactly like `dasp_sample`'s canonical
//! conversion (which is what CPAL itself uses): signed integers divide by
//! `MIN` as a positive magnitude (so `MIN -> -1.0` and `MAX -> just below
//! 1.0`), unsigned integers are biased to signed first. The conversion is
//! pure, allocation-free and usable directly from the audio callback.

/// Sample formats accepted by the capture pipeline.
///
/// `I24`/`U24` are 24-bit values carried in the low three bytes of an
/// `i32`/`u32` (sign-extended for `I24`), matching WASAPI's 24-in-32
/// packing and CPAL's `I24`/`U24` newtypes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SampleFormat {
    /// 8-bit signed.
    I8,
    /// 16-bit signed.
    I16,
    /// 24-bit signed (in the low three bytes of an `i32`).
    I24,
    /// 32-bit signed.
    I32,
    /// 64-bit signed.
    I64,
    /// 8-bit unsigned.
    U8,
    /// 16-bit unsigned.
    U16,
    /// 24-bit unsigned (in the low three bytes of a `u32`).
    U24,
    /// 32-bit unsigned.
    U32,
    /// 64-bit unsigned.
    U64,
    /// 32-bit float.
    F32,
    /// 64-bit float.
    F64,
}

/// Conversion of one sample into normalized `f32`.
pub trait ToF32: Copy {
    /// Convert to `[-1.0, 1.0)`.
    fn to_f32_norm(self) -> f32;
}

impl ToF32 for i8 {
    fn to_f32_norm(self) -> f32 {
        self as f32 / 128.0
    }
}

impl ToF32 for i16 {
    fn to_f32_norm(self) -> f32 {
        self as f32 / 32768.0
    }
}

impl ToF32 for i32 {
    fn to_f32_norm(self) -> f32 {
        self as f32 / 2_147_483_648.0
    }
}

impl ToF32 for i64 {
    fn to_f32_norm(self) -> f32 {
        (self as f64 / 9_223_372_036_854_775_808.0) as f32
    }
}

impl ToF32 for u8 {
    fn to_f32_norm(self) -> f32 {
        (self as f32 - 128.0) / 128.0
    }
}

impl ToF32 for u16 {
    fn to_f32_norm(self) -> f32 {
        (self as f32 - 32768.0) / 32768.0
    }
}

impl ToF32 for u32 {
    fn to_f32_norm(self) -> f32 {
        ((self as f64 - 2_147_483_648.0) / 2_147_483_648.0) as f32
    }
}

impl ToF32 for u64 {
    fn to_f32_norm(self) -> f32 {
        ((self as f64 - 9_223_372_036_854_775_808.0) / 9_223_372_036_854_775_808.0) as f32
    }
}

impl ToF32 for f32 {
    fn to_f32_norm(self) -> f32 {
        self
    }
}

impl ToF32 for f64 {
    fn to_f32_norm(self) -> f32 {
        self as f32
    }
}

/// Convert a raw 24-bit signed sample (sign-extended in the low three
/// bytes of an `i32`) to normalized `f32`.
pub fn i24_raw_to_f32(raw: i32) -> f32 {
    // Value is already sign-extended into i32; scale by 2^23.
    (raw << 8) as f32 / 2_147_483_648.0
}

/// Convert a raw 24-bit unsigned sample (zero-extended in the low three
/// bytes of a `u32`) to normalized `f32`.
pub fn u24_raw_to_f32(raw: u32) -> f32 {
    // Re-center around 2^23, then use the i32 scale.
    (((raw as i64) - 8_388_608) << 8) as f32 / 2_147_483_648.0
}

/// Convert a whole slice into `dst` (same length required).
pub fn convert_slice<T: ToF32>(src: &[T], dst: &mut [f32]) {
    assert_eq!(src.len(), dst.len(), "convert_slice length mismatch");
    for (s, d) in src.iter().zip(dst.iter_mut()) {
        *d = s.to_f32_norm();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-6, "{a} !~ {b}");
    }

    #[test]
    fn signed_endpoints_map_to_unit_range() {
        assert_close(i8::MIN.to_f32_norm(), -1.0);
        assert_close(i8::MAX.to_f32_norm(), 127.0 / 128.0);
        assert_close(i16::MIN.to_f32_norm(), -1.0);
        assert_close(i16::MAX.to_f32_norm(), 32767.0 / 32768.0);
        assert_close(i32::MIN.to_f32_norm(), -1.0);
        assert_close(i64::MIN.to_f32_norm(), -1.0);
        assert_close(0i16.to_f32_norm(), 0.0);
    }

    #[test]
    fn unsigned_endpoints_map_to_unit_range() {
        assert_close(u8::MIN.to_f32_norm(), -1.0);
        assert_close(u8::MAX.to_f32_norm(), 127.0 / 128.0);
        assert_close(u16::MIN.to_f32_norm(), -1.0);
        assert_close(32768u16.to_f32_norm(), 0.0);
        assert_close(u32::MIN.to_f32_norm(), -1.0);
        assert_close(2_147_483_648u32.to_f32_norm(), 0.0);
        assert_close(u64::MIN.to_f32_norm(), -1.0);
    }

    #[test]
    fn float_passthrough() {
        assert_close(0.25f32.to_f32_norm(), 0.25);
        assert_close(0.25f64.to_f32_norm(), 0.25);
        assert_close((-0.75f64).to_f32_norm(), -0.75);
    }

    #[test]
    fn i24_raw_matches_i16_scale_semantics() {
        // 24-bit -8388608 -> -1.0, 0 -> 0.0, 8388607 -> just under 1.0.
        assert_close(i24_raw_to_f32(-8_388_608), -1.0);
        assert_close(i24_raw_to_f32(0), 0.0);
        assert_close(i24_raw_to_f32(8_388_607), 8_388_607.0 / 8_388_608.0);
    }

    #[test]
    fn u24_raw_is_biased() {
        assert_close(u24_raw_to_f32(0), -1.0);
        assert_close(u24_raw_to_f32(8_388_608), 0.0);
        assert_close(u24_raw_to_f32(16_777_215), 8_388_607.0 / 8_388_608.0);
    }

    #[test]
    fn conversions_are_monotonic() {
        let mut prev = f32::NEG_INFINITY;
        for v in [i16::MIN, -12345, -1, 0, 1, 12345, i16::MAX] {
            let x = v.to_f32_norm();
            assert!(x > prev || v == i16::MIN);
            prev = x;
        }
    }

    #[test]
    fn convert_slice_matches_scalar() {
        let src = [0i16, 16384, -16384, i16::MIN, i16::MAX];
        let mut dst = [0.0f32; 5];
        convert_slice(&src, &mut dst);
        for (s, d) in src.iter().zip(dst.iter()) {
            assert_close(*d, s.to_f32_norm());
        }
    }
}
