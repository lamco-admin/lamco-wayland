//! The eight orientations a rectangular picture can be in, as one group: A
//! mirror left to right, then zero to three quarter turns counter-clockwise.
//! Composition and inversion are worked out on that pair, so the table is
//! never written out by hand.

use crate::{PicturePoint, PictureRect};

/// The eight orientations of a picture, with the values `wl_output.transform`
/// and `SPA_META_VideoTransform` give them.
///
/// Read as an operation, a variant says where each pixel of a picture goes: A
/// `Mirrored*` variant mirrors left to right first and then turns, and turns
/// are counter-clockwise, as `wl_output` defines them. As a declared value it's
/// the transform that was applied to the buffer, so the correction is its
/// [`inverse`](Self::inverse).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FrameTransform {
    /// `normal` (0): No transform.
    #[default]
    Upright = 0,
    /// `90` (1): A quarter turn counter-clockwise.
    Turned90 = 1,
    /// `180` (2): A half turn.
    Turned180 = 2,
    /// `270` (3): Three quarter turns counter-clockwise, which is a quarter turn clockwise.
    Turned270 = 3,
    /// `flipped` (4): A mirror left to right.
    Mirrored = 4,
    /// `flipped_90` (5): A mirror left to right, then a quarter turn counter-clockwise.
    MirroredTurned90 = 5,
    /// `flipped_180` (6): A mirror left to right, then a half turn, which
    /// together flip the picture top to bottom. Rows stored bottom-up are in
    /// this layout.
    VerticalFlip = 6,
    /// `flipped_270` (7): A mirror left to right, then three quarter turns counter-clockwise.
    MirroredTurned270 = 7,
}

impl FrameTransform {
    /// All eight, in value order: `ALL[n]` is the transform with value `n`.
    pub const ALL: [Self; 8] = [
        Self::Upright,
        Self::Turned90,
        Self::Turned180,
        Self::Turned270,
        Self::Mirrored,
        Self::MirroredTurned90,
        Self::VerticalFlip,
        Self::MirroredTurned270,
    ];

    /// The transform for a `wl_output` or `SPA_META_VideoTransform` value, or
    /// `None` when the value isn't one of the eight.
    pub fn from_wl_code(code: u32) -> Option<Self> {
        Self::ALL.get(code as usize).copied()
    }

    /// The value `wl_output` and `SPA_META_VideoTransform` give this transform.
    pub fn wl_code(self) -> u32 {
        self as u32
    }

    /// A short name for this transform, for configuration files and logs. A
    /// name reads exactly like the value a producer declares, so a setting and
    /// a declaration of the same transform mean the same thing:
    ///
    /// | Name | Value | What it does to the picture |
    /// |------|------:|-----------------------------|
    /// | `none` | 0 | Nothing |
    /// | `90` | 1 | A quarter turn counter-clockwise |
    /// | `180` | 2 | A half turn |
    /// | `270` | 3 | Three quarter turns counter-clockwise |
    /// | `flipped` | 4 | A mirror left to right |
    /// | `flipped-90` | 5 | A mirror left to right, then a quarter turn counter-clockwise |
    /// | `flipped-180` | 6 | A flip top to bottom |
    /// | `flipped-270` | 7 | A mirror left to right, then three quarter turns counter-clockwise |
    ///
    /// Like a declared value, a name says what was done to the picture, and the
    /// correction that makes it upright is the transform's
    /// [`inverse`](Self::inverse): `90` is a buffer turned a quarter
    /// counter-clockwise, which the correction turns back. The names are the
    /// `wl_output.transform` entry names with a hyphen for the underscore,
    /// except that the identity is written `none` where the protocol says
    /// `normal`; [`from_config_name`](Self::from_config_name) reads both.
    pub fn config_name(self) -> &'static str {
        match self {
            Self::Upright => "none",
            Self::Turned90 => "90",
            Self::Turned180 => "180",
            Self::Turned270 => "270",
            Self::Mirrored => "flipped",
            Self::MirroredTurned90 => "flipped-90",
            Self::VerticalFlip => "flipped-180",
            Self::MirroredTurned270 => "flipped-270",
        }
    }

    /// The transform a [`config_name`](Self::config_name) names, the same one a
    /// producer declares with that value. `normal`, the protocol's name for the
    /// identity, is read as `none`. Any other string gives `None`, including a
    /// setting such as `auto` that leaves the transform to be detected.
    pub fn from_config_name(name: &str) -> Option<Self> {
        if name == "normal" {
            return Some(Self::Upright);
        }
        Self::ALL.into_iter().find(|t| t.config_name() == name)
    }

    /// True for `Upright` and `VerticalFlip`: The two layouts a copy can
    /// produce in its one pass by choosing the order it writes the rows in.
    pub fn is_row_reversal(self) -> bool {
        matches!(self, Self::Upright | Self::VerticalFlip)
    }

    /// True for the four transforms that swap a picture's width and height.
    pub fn swaps_extent(self) -> bool {
        self.quarter_turns() % 2 == 1
    }

    /// `self`, then `next`, as one transform.
    pub fn then(self, next: Self) -> Self {
        // A mirror applied after a turn is the opposite turn applied after the
        // mirror, so moving `next`'s mirror in front of `self`'s turns negates them.
        let carried_turns = if next.is_mirrored() {
            4 - self.quarter_turns()
        } else {
            self.quarter_turns()
        };
        Self::from_mirror_and_turns(
            self.is_mirrored() != next.is_mirrored(),
            carried_turns + next.quarter_turns(),
        )
    }

    /// `self` followed by a flip top to bottom when `flipped` is set.
    ///
    /// wlr-screencopy's `Y_INVERT` describes the stored rows and the output
    /// transform describes the content, which is this order.
    pub fn with_vertical_flip(self, flipped: bool) -> Self {
        if flipped { self.then(Self::VerticalFlip) } else { self }
    }

    /// The transform that undoes `self`.
    pub fn inverse(self) -> Self {
        // Every mirrored variant is a reflection, and a reflection undoes itself.
        if self.is_mirrored() {
            self
        } else {
            Self::from_mirror_and_turns(false, 4 - self.quarter_turns())
        }
    }

    /// Width and height of a `width` by `height` picture after this transform.
    pub fn output_extent(self, width: u32, height: u32) -> (u32, u32) {
        if self.swaps_extent() {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// Where a rectangle of a `width` by `height` picture lands after this
    /// transform. A rectangle that reaches past the picture is treated as
    /// ending at its edge.
    pub fn map_rect(self, rect: PictureRect, width: u32, height: u32) -> PictureRect {
        let from_right = width.saturating_sub(rect.x.saturating_add(rect.width));
        let from_bottom = height.saturating_sub(rect.y.saturating_add(rect.height));
        let (x, y) = match self {
            Self::Upright => (rect.x, rect.y),
            Self::Turned90 => (rect.y, from_right),
            Self::Turned180 => (from_right, from_bottom),
            Self::Turned270 => (from_bottom, rect.x),
            Self::Mirrored => (from_right, rect.y),
            Self::MirroredTurned90 => (rect.y, rect.x),
            Self::VerticalFlip => (rect.x, from_bottom),
            Self::MirroredTurned270 => (from_bottom, from_right),
        };
        let (mapped_width, mapped_height) = self.output_extent(rect.width, rect.height);
        PictureRect {
            x,
            y,
            width: mapped_width,
            height: mapped_height,
        }
    }

    /// Where a point of a `width` by `height` picture lands after this
    /// transform. A point outside the picture stays outside, on the matching side.
    pub fn map_point(self, point: PicturePoint, width: u32, height: u32) -> PicturePoint {
        let last_column = i64::from(width) - 1;
        let last_row = i64::from(height) - 1;
        let (px, py) = (i64::from(point.x), i64::from(point.y));
        let (x, y) = match self {
            Self::Upright => (px, py),
            Self::Turned90 => (py, last_column - px),
            Self::Turned180 => (last_column - px, last_row - py),
            Self::Turned270 => (last_row - py, px),
            Self::Mirrored => (last_column - px, py),
            Self::MirroredTurned90 => (py, px),
            Self::VerticalFlip => (px, last_row - py),
            Self::MirroredTurned270 => (last_row - py, last_column - px),
        };
        PicturePoint {
            x: x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            y: y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        }
    }

    fn is_mirrored(self) -> bool {
        self as u8 >= 4
    }

    fn quarter_turns(self) -> u8 {
        self as u8 % 4
    }

    fn from_mirror_and_turns(mirrored: bool, turns: u8) -> Self {
        Self::ALL[usize::from(mirrored) * 4 + usize::from(turns % 4)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture whose every pixel is a different number, so that where each
    /// one ends up can be read back.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Grid {
        width: u32,
        height: u32,
        cells: Vec<u32>,
    }

    impl Grid {
        fn numbered(width: u32, height: u32) -> Self {
            Self {
                width,
                height,
                cells: (0..width * height).collect(),
            }
        }

        fn at(&self, x: u32, y: u32) -> u32 {
            self.cells[(y * self.width + x) as usize]
        }

        fn mirrored_left_to_right(&self) -> Self {
            let mut out = self.clone();
            for y in 0..self.height {
                for x in 0..self.width {
                    out.cells[(y * self.width + x) as usize] = self.at(self.width - 1 - x, y);
                }
            }
            out
        }

        fn flipped_top_to_bottom(&self) -> Self {
            let mut out = self.clone();
            for y in 0..self.height {
                for x in 0..self.width {
                    out.cells[(y * self.width + x) as usize] = self.at(x, self.height - 1 - y);
                }
            }
            out
        }

        /// A quarter turn counter-clockwise: the right hand column becomes the top row.
        fn turned_counter_clockwise(&self) -> Self {
            let (width, height) = (self.height, self.width);
            let mut cells = Vec::with_capacity(self.cells.len());
            for y in 0..height {
                for x in 0..width {
                    cells.push(self.at(self.width - 1 - y, x));
                }
            }
            Self { width, height, cells }
        }

        /// The definition of each variant in the two primitives, written out
        /// one variant at a time so that it shares nothing with the arithmetic
        /// under test.
        fn transformed(&self, transform: FrameTransform) -> Self {
            let turned = |grid: &Self, quarter_turns: u32| {
                (0..quarter_turns).fold(grid.clone(), |g, _| g.turned_counter_clockwise())
            };
            match transform {
                FrameTransform::Upright => self.clone(),
                FrameTransform::Turned90 => turned(self, 1),
                FrameTransform::Turned180 => turned(self, 2),
                FrameTransform::Turned270 => turned(self, 3),
                FrameTransform::Mirrored => self.mirrored_left_to_right(),
                FrameTransform::MirroredTurned90 => turned(&self.mirrored_left_to_right(), 1),
                FrameTransform::VerticalFlip => turned(&self.mirrored_left_to_right(), 2),
                FrameTransform::MirroredTurned270 => turned(&self.mirrored_left_to_right(), 3),
            }
        }

        fn position_of(&self, cell: u32) -> Option<(u32, u32)> {
            let index = self.cells.iter().position(|&c| c == cell)? as u32;
            Some((index % self.width, index / self.width))
        }
    }

    /// Small, fixed and dependency-free: the same sizes and rectangles on every run.
    struct Sequence(u64);

    impl Sequence {
        fn next_below(&mut self, bound: u32) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) % u64::from(bound)) as u32
        }
    }

    #[test]
    fn wl_codes_round_trip_for_all_eight() {
        for (code, transform) in FrameTransform::ALL.into_iter().enumerate() {
            assert_eq!(transform.wl_code(), code as u32);
            assert_eq!(FrameTransform::from_wl_code(code as u32), Some(transform));
        }
        assert_eq!(FrameTransform::from_wl_code(8), None);
        assert_eq!(FrameTransform::from_wl_code(u32::MAX), None);
    }

    #[test]
    fn normal_is_read_as_none_and_none_is_written() {
        assert_eq!(
            FrameTransform::from_config_name("normal"),
            Some(FrameTransform::Upright)
        );
        assert_eq!(FrameTransform::Upright.config_name(), "none");
        assert_eq!(FrameTransform::from_config_name("none"), Some(FrameTransform::Upright));
    }

    #[test]
    fn config_names_round_trip_and_reject_auto() {
        for transform in FrameTransform::ALL {
            assert_eq!(
                FrameTransform::from_config_name(transform.config_name()),
                Some(transform)
            );
        }
        assert_eq!(FrameTransform::from_config_name("auto"), None);
        assert_eq!(FrameTransform::from_config_name("sideways"), None);
        assert_eq!(
            FrameTransform::from_config_name("flipped-180"),
            Some(FrameTransform::VerticalFlip)
        );
    }

    #[test]
    fn each_config_name_is_the_declared_value_it_names() {
        let names = [
            ("none", 0),
            ("90", 1),
            ("180", 2),
            ("270", 3),
            ("flipped", 4),
            ("flipped-90", 5),
            ("flipped-180", 6),
            ("flipped-270", 7),
        ];
        for (name, code) in names {
            assert_eq!(
                FrameTransform::from_config_name(name),
                FrameTransform::from_wl_code(code),
                "{name}"
            );
        }
        assert_ne!(
            FrameTransform::from_config_name("flipped-270"),
            Some(FrameTransform::Turned270),
            "flipped-270 keeps its mirror"
        );
    }

    #[test]
    fn the_vertical_flip_is_a_flip_top_to_bottom() {
        let grid = Grid::numbered(7, 5);
        assert_eq!(
            grid.transformed(FrameTransform::VerticalFlip),
            grid.flipped_top_to_bottom()
        );
    }

    #[test]
    fn composition_matches_pixel_oracle_for_all_pairs() {
        let grid = Grid::numbered(7, 5);
        for first in FrameTransform::ALL {
            for second in FrameTransform::ALL {
                assert_eq!(
                    grid.transformed(first.then(second)),
                    grid.transformed(first).transformed(second),
                    "{first:?} then {second:?}"
                );
            }
            assert_eq!(
                grid.transformed(first.with_vertical_flip(true)),
                grid.transformed(first).flipped_top_to_bottom(),
                "{first:?} then a vertical flip"
            );
            assert_eq!(first.with_vertical_flip(false), first);
        }
        assert_eq!(
            FrameTransform::Turned90.with_vertical_flip(true),
            FrameTransform::MirroredTurned90
        );
    }

    #[test]
    fn inverse_composes_to_upright_for_all_eight() {
        let grid = Grid::numbered(7, 5);
        for transform in FrameTransform::ALL {
            assert_eq!(transform.then(transform.inverse()), FrameTransform::Upright);
            assert_eq!(transform.inverse().then(transform), FrameTransform::Upright);
            assert_eq!(
                grid.transformed(transform).transformed(transform.inverse()),
                grid,
                "{transform:?}"
            );
        }
    }

    #[test]
    fn vertical_flip_is_its_own_inverse() {
        assert_eq!(FrameTransform::VerticalFlip.inverse(), FrameTransform::VerticalFlip);
        assert_eq!(FrameTransform::Turned90.inverse(), FrameTransform::Turned270);
    }

    #[test]
    fn map_point_matches_pixel_oracle_for_all_eight() {
        let mut sizes = Sequence(135);
        for _ in 0..12 {
            let (width, height) = (1 + sizes.next_below(9), 1 + sizes.next_below(9));
            let grid = Grid::numbered(width, height);
            for transform in FrameTransform::ALL {
                let moved = grid.transformed(transform);
                for y in 0..height {
                    for x in 0..width {
                        let mapped = transform.map_point(
                            PicturePoint {
                                x: x as i32,
                                y: y as i32,
                            },
                            width,
                            height,
                        );
                        assert_eq!(
                            moved.position_of(grid.at(x, y)),
                            Some((mapped.x as u32, mapped.y as u32)),
                            "{transform:?} of ({x}, {y}) in {width}x{height}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn map_rect_matches_pixel_oracle_for_all_eight() {
        let mut random = Sequence(2026);
        for _ in 0..40 {
            let (width, height) = (1 + random.next_below(12), 1 + random.next_below(12));
            let x = random.next_below(width);
            let y = random.next_below(height);
            let rect = PictureRect {
                x,
                y,
                width: 1 + random.next_below(width - x),
                height: 1 + random.next_below(height - y),
            };
            let grid = Grid::numbered(width, height);
            for transform in FrameTransform::ALL {
                let moved = grid.transformed(transform);
                let mapped = transform.map_rect(rect, width, height);
                let inside = |cell: u32| {
                    let (cx, cy) = (cell % width, cell / width);
                    cx >= rect.x && cx < rect.x + rect.width && cy >= rect.y && cy < rect.y + rect.height
                };
                for my in 0..moved.height {
                    for mx in 0..moved.width {
                        let in_mapped = mx >= mapped.x
                            && mx < mapped.x + mapped.width
                            && my >= mapped.y
                            && my < mapped.y + mapped.height;
                        assert_eq!(
                            in_mapped,
                            inside(moved.at(mx, my)),
                            "{transform:?} of {rect:?} in {width}x{height} at ({mx}, {my})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn output_extent_swaps_only_for_rotations() {
        for transform in FrameTransform::ALL {
            let quarter_turn = matches!(
                transform,
                FrameTransform::Turned90
                    | FrameTransform::Turned270
                    | FrameTransform::MirroredTurned90
                    | FrameTransform::MirroredTurned270
            );
            let expected = if quarter_turn { (5, 7) } else { (7, 5) };
            assert_eq!(transform.output_extent(7, 5), expected, "{transform:?}");
            assert_eq!(transform.swaps_extent(), quarter_turn);
            let moved = Grid::numbered(7, 5).transformed(transform);
            assert_eq!((moved.width, moved.height), expected);
        }
    }

    #[test]
    fn only_upright_and_the_vertical_flip_are_row_reversals() {
        let reversals: Vec<_> = FrameTransform::ALL
            .into_iter()
            .filter(|t| t.is_row_reversal())
            .collect();
        assert_eq!(reversals, [FrameTransform::Upright, FrameTransform::VerticalFlip]);
    }

    #[test]
    fn a_rectangle_past_the_edge_does_not_wrap() {
        let overhanging = PictureRect {
            x: 6,
            y: 4,
            width: 10,
            height: 10,
        };
        for transform in FrameTransform::ALL {
            let mapped = transform.map_rect(overhanging, 8, 6);
            assert!(mapped.x <= 8 && mapped.y <= 8, "{transform:?}: {mapped:?}");
        }
    }

    #[test]
    fn a_point_outside_the_picture_stays_outside() {
        let left_of = PicturePoint { x: -3, y: 2 };
        assert_eq!(
            FrameTransform::Mirrored.map_point(left_of, 10, 10),
            PicturePoint { x: 12, y: 2 }
        );
        assert_eq!(
            FrameTransform::VerticalFlip.map_point(PicturePoint { x: 4, y: -1 }, 10, 10),
            PicturePoint { x: 4, y: 10 }
        );
    }
}
