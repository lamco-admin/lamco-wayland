//! Damage rectangles and pointer positions inside a picture.

/// A rectangle inside a picture, in pixels from the top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PictureRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PictureRect {
    /// The number of pixels the rectangle covers, as a `u64` so that it can't overflow.
    pub fn area(self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// The part of a reported rectangle that lies inside a `picture_width` by
    /// `picture_height` picture, or `None` when nothing of it does.
    ///
    /// Compositors report damage that hangs over an edge, starts at a negative
    /// position or has no area.
    pub fn clipped_to_picture(
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        picture_width: u32,
        picture_height: u32,
    ) -> Option<Self> {
        let left = i64::from(x).clamp(0, i64::from(picture_width));
        let top = i64::from(y).clamp(0, i64::from(picture_height));
        let right = (i64::from(x) + i64::from(width)).clamp(0, i64::from(picture_width));
        let bottom = (i64::from(y) + i64::from(height)).clamp(0, i64::from(picture_height));
        (right > left && bottom > top).then(|| Self {
            x: left as u32,
            y: top as u32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        })
    }
}

/// A position relative to a picture's top left corner. Signed, because a
/// pointer can sit outside the picture it's reported against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PicturePoint {
    pub x: i32,
    pub y: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damage_is_clipped_to_the_picture() {
        let clip = |x, y, w, h| PictureRect::clipped_to_picture(x, y, w, h, 320, 200);
        assert_eq!(
            clip(-10, -10, 30, 30),
            Some(PictureRect {
                x: 0,
                y: 0,
                width: 20,
                height: 20
            })
        );
        assert_eq!(
            clip(310, 190, 50, 50),
            Some(PictureRect {
                x: 310,
                y: 190,
                width: 10,
                height: 10
            })
        );
        assert_eq!(clip(5, 5, 0, 9), None);
        assert_eq!(clip(400, 5, 10, 10), None);
    }
}
