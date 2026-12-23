/// Pixels in red, green, blue order.
pub(crate) struct Image {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

impl Image {
    /// Colour between pixels. Positions outside use the nearest edge.
    fn sample(&self, x: f32, y: f32) -> [u8; 3] {
        let (w, h) = (self.width as i32, self.height as i32);
        let (x, y) = (x - 0.5, y - 0.5);
        let (left, top) = (x.floor(), y.floor());
        let (fx, fy) = (x - left, y - top);
        let (left, top) = (left as i32, top as i32);
        let at = |x: i32, y: i32| (y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize * 3;
        let corners = [at(left, top), at(left + 1, top), at(left, top + 1), at(left + 1, top + 1)];
        let weights = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
        std::array::from_fn(|c| corners.iter().zip(weights).map(|(i, w)| self.rgb[i + c] as f32 * w).sum::<f32>().round() as u8)
    }

    /// Builds an image by asking for the source position of each pixel's middle.
    pub fn crop(&self, width: usize, height: usize, from: impl Fn(f32, f32) -> (f32, f32)) -> Image {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                let (sx, sy) = from(x as f32 + 0.5, y as f32 + 0.5);
                rgb.extend(self.sample(sx, sy));
            }
        }
        Image { width, height, rgb }
    }

    /// Averages all pixels that fall together when shrinking.
    pub fn resized(&self, width: usize, height: usize) -> Image {
        let range = |i: usize, from: usize, to: usize| {
            let start = i * from / to;
            start..((i + 1) * from).div_ceil(to).max(start + 1).min(from)
        };
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            let rows = range(y, self.height, height);
            for x in 0..width {
                let cols = range(x, self.width, width);
                let mut sum = [0u32; 3];
                for row in rows.clone() {
                    for p in self.rgb[(row * self.width + cols.start) * 3..(row * self.width + cols.end) * 3].as_chunks::<3>().0 {
                        sum.iter_mut().zip(p).for_each(|(s, v)| *s += *v as u32);
                    }
                }
                let n = (rows.len() * cols.len()) as u32;
                rgb.extend(sum.map(|s| ((s + n / 2) / n) as u8));
            }
        }
        Image { width, height, rgb }
    }

    /// Turns the image clockwise by 90 degrees.
    pub fn quarter_turn(&self) -> Image {
        let mut rgb = Vec::with_capacity(self.rgb.len());
        for x in 0..self.width {
            for y in (0..self.height).rev() {
                let i = (y * self.width + x) * 3;
                rgb.extend_from_slice(&self.rgb[i..i + 3]);
            }
        }
        Image { width: self.height, height: self.width, rgb }
    }

    /// Straightens an image whose lines slope by `angle`.
    pub fn rotated(&self, angle: f32) -> Image {
        let (sin, cos) = angle.sin_cos();
        let (mx, my) = (self.width as f32 / 2.0, self.height as f32 / 2.0);
        self.crop(self.width, self.height, |x, y| (mx + (x - mx) * cos - (y - my) * sin, my + (x - mx) * sin + (y - my) * cos))
    }

    pub fn gray(&self) -> Vec<u8> {
        self.rgb.as_chunks::<3>().0.iter().map(|p| ((p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8) as u8).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_and_shrinking() {
        let gray = |v: &[u8]| v.iter().flat_map(|v| [*v; 3]).collect::<Vec<u8>>();
        let img = Image { width: 2, height: 2, rgb: gray(&[10, 20, 30, 40]) };
        assert_eq!(img.quarter_turn().rgb, gray(&[30, 10, 40, 20]));
        assert_eq!(img.resized(1, 1).rgb, gray(&[25]));
        assert_eq!(img.rotated(0.0).rgb, img.rgb);
    }
}
