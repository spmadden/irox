// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors
//

use alloc::vec::Vec;
use core::fmt::Formatter;
use irox_bits::{BitStreamDecoder, Bits, BitsError, BitsErrorKind};
use irox_tools::cfg_feature_egui;

#[cfg(not(feature = "std"))]
#[allow(unused_imports)]
use irox_tools::f64::FloatExt;

#[derive(Debug, Default, Copy, Clone, Eq, PartialEq, Hash)]
pub struct RGBColor {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}
impl From<[u8; 3]> for RGBColor {
    fn from(value: [u8; 3]) -> Self {
        let [red, green, blue] = value;
        RGBColor { red, green, blue }
    }
}
impl RGBColor {
    pub const fn new(red: u8, green: u8, blue: u8) -> RGBColor {
        RGBColor { red, green, blue }
    }
    pub const fn as_color(self) -> Color {
        Color::RGB(self)
    }
    #[allow(clippy::float_cmp)]
    pub fn to_hsv(&self) -> HSVColor {
        let r = self.red as f64 / 255.0;
        let g = self.green as f64 / 255.0;
        let b = self.blue as f64 / 255.0;

        let v = r.max(g.max(b));
        let m = r.min(g.min(b));
        let c = v - m;
        let _l = v - c / 2.;

        let h = if c == 0.0 {
            0.0
        } else if v == r {
            60. * ((g - b) / c % 6.0)
        } else if v == g {
            60. * ((b - r) / c + 2.0)
        } else {
            // v = b
            60. * ((r - g) / c + 4.0)
        };
        let s = if v == 0.0 { 0.0 } else { c / v };
        HSVColor {
            hue: h,
            saturation: s,
            value: v,
        }
    }
}
/// per https://www.w3.org/TR/WCAG20/#relativeluminancedef
pub fn srgb_relative_luminance_value(value: u8) -> f64 {
    let v = value as f64 / 255.;
    if v <= 0.03928 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
pub struct ARGBColor {
    pub alpha: u8,
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}
impl From<[u8; 4]> for ARGBColor {
    fn from(value: [u8; 4]) -> Self {
        let [alpha, red, green, blue] = value;
        Self {
            alpha,
            red,
            green,
            blue,
        }
    }
}
impl ARGBColor {
    pub fn to_rgb(&self) -> RGBColor {
        RGBColor {
            red: self.red,
            green: self.green,
            blue: self.blue,
        }
    }
}

#[derive(Debug, Default, Copy, Clone, PartialEq)]
pub struct HSVColor {
    /// Hue range [0,360)
    pub hue: f64,
    /// Saturation range [0,1]
    pub saturation: f64,
    /// Value range [0..1]
    pub value: f64,
}
impl HSVColor {
    #[must_use]
    pub const fn new(hue: f64, saturation: f64, value: f64) -> Self {
        Self {
            hue,
            saturation,
            value,
        }
    }
    #[must_use]
    pub const fn to_rgb(&self) -> RGBColor {
        let HSVColor {
            hue,
            saturation,
            value,
        } = *self;
        let saturation = saturation.clamp(0.0, 1.0);
        let value = value.clamp(0.0, 1.0);
        let c = value * saturation;
        let hprime = hue / 60.;
        let adj = (hprime % 2.) - 1.;
        let adj = 1. - adj.abs();
        let x = c * adj;
        let m = value - c;
        let [r, g, b] = match hue {
            ..60.0 => [c, x, 0.0],
            60.0..120.0 => [x, c, 0.0],
            120.0..180.0 => [0.0, c, x],
            180.0..240.0 => [0.0, x, c],
            240.0..300.0 => [x, 0.0, c],
            _ => [c, 0.0, x],
        };
        let red = ((r + m) * 255.) as u8;
        let green = ((g + m) * 255.) as u8;
        let blue = ((b + m) * 255.) as u8;
        RGBColor { red, green, blue }
    }
}

impl Eq for HSVColor {}
impl From<HSVColor> for RGBColor {
    fn from(value: HSVColor) -> Self {
        value.to_rgb()
    }
}
#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
pub struct Greyscale8Bit {
    pub value: u8,
}
impl Greyscale8Bit {
    pub fn to_rgb(&self) -> RGBColor {
        RGBColor {
            red: self.value,
            green: self.value,
            blue: self.value,
        }
    }
}
impl From<u8> for Greyscale8Bit {
    fn from(value: u8) -> Self {
        Self { value }
    }
}
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Color {
    RGB(RGBColor),

    ARGB(ARGBColor),

    HSV(HSVColor),

    Greyscale(Greyscale8Bit),

    Raw([u8; 4]),
}
impl Default for Color {
    fn default() -> Self {
        Color::default()
    }
}

impl Color {
    #[must_use]
    pub const fn default() -> Self {
        Self::rgb_hex(0x0)
    }
    #[must_use]
    pub const fn rgb_parts(red: u8, green: u8, blue: u8) -> Self {
        Self::RGB(RGBColor { red, green, blue })
    }
    #[must_use]
    pub const fn argb_parts(alpha: u8, red: u8, green: u8, blue: u8) -> Self {
        Self::ARGB(ARGBColor {
            alpha,
            red,
            green,
            blue,
        })
    }
    #[must_use]
    pub const fn argb_array(arr: &[u8; 4]) -> Self {
        let [alpha, red, green, blue] = *arr;
        Self::argb_parts(alpha, red, green, blue)
    }
    #[must_use]
    pub const fn rgb_array(arr: &[u8; 3]) -> Self {
        let [red, green, blue] = *arr;
        Self::rgb_parts(red, green, blue)
    }
    #[must_use]
    pub const fn rgb_hex(hex: u32) -> Self {
        let [_a, red, green, blue] = hex.to_be_bytes();
        Self::rgb_parts(red, green, blue)
    }
    #[must_use]
    pub const fn argb_hex(hex: u32) -> Self {
        let [alpha, red, green, blue] = hex.to_be_bytes();
        Self::argb_parts(alpha, red, green, blue)
    }
    #[must_use]
    pub const fn hsv(hue: u16, sat: u8, value: u8) -> Self {
        Self::HSV(HSVColor {
            hue: hue as f64,
            saturation: sat as f64 / 255.0,
            value: value as f64 / 255.0,
        })
    }
    ///
    /// Hue => [0..360]
    /// Sat => [0..1]
    /// Lum => [0..1]
    #[must_use]
    pub const fn hsl(hue: u16, sat: f64, lum: f64) -> Self {
        let value = lum + sat * lum.min(1.0 - lum);
        let sat = if value.abs() < 0.001 {
            0.0
        } else {
            2.0 * (1.0 - lum / value)
        };
        Self::HSV(HSVColor {
            hue: hue as f64,
            saturation: sat,
            value,
        })
    }

    #[must_use]
    pub const fn to_rgb(&self) -> Self {
        match self {
            Self::RGB(_) | Self::ARGB(_) => *self,

            Self::Raw(val) => Self::argb_array(val),
            Self::HSV(hsv) => Self::RGB(hsv.to_rgb()),
            Self::Greyscale(g) => {
                let v = g.value;
                Self::argb_array(&[0xFF, v, v, v])
            }
        }
    }
    pub const fn as_rgb(&self) -> RGBColor {
        let [r, g, b] = self.rgb_values();
        RGBColor::new(r, g, b)
    }
    #[must_use]
    pub const fn rgb_values(&self) -> [u8; 3] {
        match self {
            Color::RGB(v) => [v.red, v.green, v.blue],
            Color::ARGB(a) => [a.red, a.green, a.blue],
            Color::HSV(h) => {
                let v = h.to_rgb();
                [v.red, v.green, v.blue]
            }
            Color::Raw(v) => {
                let [_, red, green, blue] = *v;
                [red, green, blue]
            }
            Color::Greyscale(g) => {
                let v = g.value;
                [v, v, v]
            }
        }
    }
    #[must_use]
    pub const fn argb_values(&self) -> [u8; 4] {
        match self {
            Color::RGB(v) => [255, v.red, v.green, v.blue],
            Color::ARGB(a) => [a.alpha, a.red, a.green, a.blue],
            Color::HSV(h) => {
                let v = h.to_rgb();
                [255, v.red, v.green, v.blue]
            }
            Color::Raw(v) => {
                let [alpha, red, green, blue] = *v;
                [alpha, red, green, blue]
            }
            Color::Greyscale(g) => {
                let v = g.value;
                [0xFF, v, v, v]
            }
        }
    }
    #[must_use]
    pub fn luminance(&self) -> f64 {
        //  using ITU-R Recommendation BT. 709 values
        let [r, g, b] = self.rgb_values();
        let r = srgb_relative_luminance_value(r) * 0.2126;
        let g = srgb_relative_luminance_value(g) * 0.7152;
        let b = srgb_relative_luminance_value(b) * 0.0722;
        r + g + b
    }
    #[must_use]
    pub const fn invert(&self) -> Self {
        let [r, g, b] = self.rgb_values();
        let red = 255 - r;
        let green = 255 - g;
        let blue = 255 - b;
        Self::RGB(RGBColor { red, green, blue })
    }
    #[must_use]
    pub fn invert_black_white(&self) -> Self {
        let lum = self.luminance();
        // golden ratio gamma corrected (1.0 - phi) ^ 2.2
        if lum > 0.3469 {
            Color::rgb_hex(0x000000)
        } else {
            Color::rgb_hex(0xffffff)
        }
    }

    pub fn to_hsv(&self) -> HSVColor {
        match self {
            Color::RGB(r) => r.to_hsv(),
            Color::ARGB(a) => a.to_rgb().to_hsv(),
            Color::HSV(h) => *h,
            Color::Greyscale(g) => g.to_rgb().to_hsv(),
            Color::Raw(r) => {
                let [_a, red, green, blue] = *r;
                RGBColor { red, green, blue }.to_hsv()
            }
        }
    }
}
cfg_feature_egui! {
    impl From<Color> for egui::Color32 {
        fn from(value: Color) -> Self {
            let [a, r,g,b] = value.argb_values();
            egui::ecolor::Color32::from_rgba_unmultiplied(r,g,b,a)
        }
    }
    impl From<&Color> for egui::Color32 {
        fn from(value: &Color) -> Self {
            let [a, r,g,b] = value.argb_values();
            egui::ecolor::Color32::from_rgba_unmultiplied(r,g,b,a)
        }
    }
}
impl core::fmt::Display for Color {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        let vals = self.rgb_values();
        irox_tools::hex::to_hex_fmt(&vals, f)
    }
}
pub enum MaybeIndexed {
    Indexed(ColorDepth, IndexedColor),
    Raw(ColorDepth),
}
impl MaybeIndexed {
    pub fn next_color_part<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
    ) -> Result<Color, BitsError> {
        match self {
            MaybeIndexed::Indexed(depth, ic) => ic.next_indexed_color(inp, depth),
            MaybeIndexed::Raw(depth) => depth.next_rgb_pixel(inp).map(RGBColor::as_color),
        }
    }
    pub fn next_argb_pixel<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
    ) -> Result<ARGBColor, BitsError> {
        match self {
            MaybeIndexed::Indexed(depth, indexed) => {
                let raw = indexed.next_indexed_color(inp, depth)?;
                Ok(raw.argb_values().into())
            }
            MaybeIndexed::Raw(depth) => depth.next_argb_pixel(inp),
        }
    }
    pub fn next_rgb_pixel<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
    ) -> Result<RGBColor, BitsError> {
        match self {
            MaybeIndexed::Indexed(depth, indexed) => {
                let raw = indexed.next_indexed_color(inp, depth)?;
                Ok(raw.rgb_values().into())
            }
            MaybeIndexed::Raw(depth) => depth.next_rgb_pixel(inp),
        }
    }
    pub fn next_greyscale_pixel<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
    ) -> Result<Greyscale8Bit, BitsError> {
        match self {
            MaybeIndexed::Indexed(depth, indexed) => {
                let raw = indexed.next_indexed_color(inp, depth)?;
                Ok(Greyscale8Bit {
                    value: raw.rgb_values()[0],
                })
            }
            MaybeIndexed::Raw(depth) => depth.next_greyscale_pixel(inp),
        }
    }
}
pub struct IndexedColor {
    pub index: Vec<Color>,
}
impl IndexedColor {
    pub fn next_indexed_color<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
        depth: &ColorDepth,
    ) -> Result<Color, BitsError> {
        let raw = depth.next_raw_color_part(inp)?;
        self.index
            .get(raw as usize)
            .copied()
            .ok_or_else(|| BitsError::new(BitsErrorKind::FormatError, "Invalid index"))
    }
}

pub enum ColorDepth {
    OneBitPerColor,
    TwoBitPerColor,
    ThreeBitPerColor,
    FourBitPerColor,
    OneBytePerColor,
    TwoBytePerColor,
}
impl ColorDepth {
    pub fn bits_per_color(&self) -> u8 {
        match self {
            ColorDepth::OneBitPerColor => 1,
            ColorDepth::TwoBitPerColor => 2,
            ColorDepth::ThreeBitPerColor => 3,
            ColorDepth::FourBitPerColor => 4,
            ColorDepth::OneBytePerColor => 8,
            ColorDepth::TwoBytePerColor => 16,
        }
    }
    pub fn next_raw_color_part<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
    ) -> Result<u16, BitsError> {
        Ok(inp.read_u32_bits(self.bits_per_color())? as u16)
    }
    pub fn next_byte_stretched_color<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
    ) -> Result<u8, BitsError> {
        let v = self.next_raw_color_part(inp)?;
        let shift = self.bits_per_color() - 1;
        Ok(v as u8 * (0xFFu8 >> shift))
    }
    pub fn next_greyscale_pixel<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
    ) -> Result<Greyscale8Bit, BitsError> {
        Ok(Greyscale8Bit {
            value: self.next_byte_stretched_color(inp)?,
        })
    }
    pub fn next_rgb_pixel<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
    ) -> Result<RGBColor, BitsError> {
        Ok(RGBColor {
            red: self.next_byte_stretched_color(inp)?,
            green: self.next_byte_stretched_color(inp)?,
            blue: self.next_byte_stretched_color(inp)?,
        })
    }
    pub fn next_argb_pixel<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
    ) -> Result<ARGBColor, BitsError> {
        Ok(ARGBColor {
            alpha: self.next_byte_stretched_color(inp)?,
            red: self.next_byte_stretched_color(inp)?,
            green: self.next_byte_stretched_color(inp)?,
            blue: self.next_byte_stretched_color(inp)?,
        })
    }
    pub fn next_rgba_pixel<T: Bits>(
        &self,
        inp: &mut BitStreamDecoder<T>,
    ) -> Result<ARGBColor, BitsError> {
        Ok(ARGBColor {
            red: self.next_byte_stretched_color(inp)?,
            green: self.next_byte_stretched_color(inp)?,
            blue: self.next_byte_stretched_color(inp)?,
            alpha: self.next_byte_stretched_color(inp)?,
        })
    }
}
