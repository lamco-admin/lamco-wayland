//! What a source says about the layout of its rows, and what that rests on.

use crate::FrameTransform;

/// What a statement about a frame's orientation rests on.
///
/// One set of names serves the claim a source makes, a verdict a consumer
/// reaches from the pixels and what's shown to the user, so that each can say
/// where it came from in the same words. Only a [`Declared`](Self::Declared)
/// transform moves the producer's damage rectangles and pointer positions; a
/// transform on any other basis moves the pixels alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Basis {
    /// A choice someone made by hand, such as a configuration value. A
    /// decision, not a claim about the source.
    Setting,
    /// Stated by the producer with the frame: Transform metadata, a negative
    /// stride, or a y-inverted flag such as wlr-screencopy's `Y_INVERT`. A
    /// check of the pixels never overturns a declared claim, as it may a claim
    /// on any other basis; pixels that contradict one are reported, not acted on.
    Declared,
    /// From what the compositor, at its version, is known to do.
    Capability,
    /// Read back from an earlier run's verdict and not yet checked against this run.
    Remembered,
    /// Found by showing a known picture and looking for it in the capture.
    Calibrated,
    /// Found by comparing the delivered pixels with the damage the producer reported.
    Verified,
    /// Nothing states it and nothing has judged it yet.
    Unjudged,
}

impl Basis {
    /// A short lowercase name for logs and saved state, different for each basis.
    pub fn name(self) -> &'static str {
        match self {
            Self::Setting => "setting",
            Self::Declared => "declared",
            Self::Capability => "capability",
            Self::Remembered => "remembered",
            Self::Calibrated => "calibrated",
            Self::Verified => "verified",
            Self::Unjudged => "unjudged",
        }
    }
}

/// What a [`Known`](OrientationClaim::Known) claim rests on: The two bases on
/// which something other than the producer can say what the producer does.
///
/// ```
/// use lamco_frame_orientation::{Basis, FrameTransform, KnownBasis, OrientationClaim};
///
/// let claim = OrientationClaim::Known {
///     transform: FrameTransform::VerticalFlip,
///     basis: KnownBasis::Calibrated,
/// };
/// assert_eq!(claim, OrientationClaim::calibrated(FrameTransform::VerticalFlip));
/// assert_eq!(claim.basis(), Basis::Calibrated);
/// ```
///
/// A `Known` claim can't rest on any other basis:
///
/// ```compile_fail
/// use lamco_frame_orientation::{Basis, FrameTransform, OrientationClaim};
///
/// let claim = OrientationClaim::Known {
///     transform: FrameTransform::VerticalFlip,
///     basis: Basis::Declared,
/// };
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KnownBasis {
    /// From what the compositor, at its version, is known to do:
    /// [`Basis::Capability`].
    Capability,
    /// From a calibration, in which a known picture was shown and found in the
    /// capture: [`Basis::Calibrated`].
    Calibrated,
}

impl From<KnownBasis> for Basis {
    fn from(basis: KnownBasis) -> Self {
        match basis {
            KnownBasis::Capability => Self::Capability,
            KnownBasis::Calibrated => Self::Calibrated,
        }
    }
}

/// What's said about the layout of the rows a source delivers, before anyone
/// has looked at the pixels.
///
/// A claim holds the transform that was stated, one of the eight: The one that
/// was applied to the upright picture to give the buffer, as
/// `SPA_META_VideoTransform` documents it, with rotations counter-clockwise as
/// `wl_output` defines them. The correction that makes the picture upright is
/// its [`inverse`](FrameTransform::inverse).
///
/// The producer's damage rectangles and pointer positions follow only the
/// declared part: The transform of a [`Declared`](Self::Declared) claim
/// moves them along with the pixels, and the transform of a
/// [`Known`](Self::Known) claim, a setting or a correction found from the
/// pixels moves the pixels alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrientationClaim {
    /// The producer states the layout of its own rows.
    Declared(FrameTransform),
    /// The producer states nothing, and something else says what it does: The
    /// compositor's known behaviour or a calibration, and nothing else.
    /// [`known_by_capability`](Self::known_by_capability) and
    /// [`calibrated`](Self::calibrated) build one.
    Known {
        /// The transform the claim states.
        transform: FrameTransform,
        /// What says so.
        basis: KnownBasis,
    },
    /// Nothing says. Missing metadata isn't a claim of upright, since some
    /// producers send bottom-up rows with no metadata and a positive stride.
    Unknown,
}

impl OrientationClaim {
    /// A claim from what the compositor, at its version, is known to do with
    /// its rows.
    pub fn known_by_capability(transform: FrameTransform) -> Self {
        Self::Known {
            transform,
            basis: KnownBasis::Capability,
        }
    }

    /// A claim from a calibration, in which a known picture was shown and
    /// found in the capture.
    pub fn calibrated(transform: FrameTransform) -> Self {
        Self::Known {
            transform,
            basis: KnownBasis::Calibrated,
        }
    }

    /// The transform the claim states, if it states one.
    pub fn transform(self) -> Option<FrameTransform> {
        match self {
            Self::Declared(transform) | Self::Known { transform, .. } => Some(transform),
            Self::Unknown => None,
        }
    }

    /// What the claim rests on. An [`Unknown`](Self::Unknown) claim rests on
    /// nothing, which is [`Basis::Unjudged`].
    pub fn basis(self) -> Basis {
        match self {
            Self::Declared(_) => Basis::Declared,
            Self::Known { basis, .. } => basis.into(),
            Self::Unknown => Basis::Unjudged,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // That a Known claim can't hold any other basis is checked at compile time,
    // by the compile_fail example on KnownBasis.
    #[test]
    fn a_known_claim_rests_on_capability_or_calibration() {
        assert_eq!(Basis::from(KnownBasis::Capability), Basis::Capability);
        assert_eq!(Basis::from(KnownBasis::Calibrated), Basis::Calibrated);
        for transform in FrameTransform::ALL {
            let by_capability = OrientationClaim::known_by_capability(transform);
            assert_eq!(by_capability.basis(), Basis::Capability);
            assert_eq!(by_capability.transform(), Some(transform));

            let calibrated = OrientationClaim::calibrated(transform);
            assert_eq!(calibrated.basis(), Basis::Calibrated);
            assert_eq!(calibrated.transform(), Some(transform));
        }
    }

    #[test]
    fn an_unknown_claim_states_no_layout() {
        assert_eq!(OrientationClaim::Unknown.transform(), None);
        assert_eq!(OrientationClaim::Unknown.basis(), Basis::Unjudged);
        assert_eq!(
            OrientationClaim::Declared(FrameTransform::Upright).transform(),
            Some(FrameTransform::Upright),
            "a stated upright is a statement, unlike no statement at all"
        );
    }

    #[test]
    fn basis_names_are_distinct() {
        let names = [
            Basis::Setting,
            Basis::Declared,
            Basis::Capability,
            Basis::Remembered,
            Basis::Calibrated,
            Basis::Verified,
            Basis::Unjudged,
        ]
        .map(Basis::name);
        for (i, a) in names.iter().enumerate() {
            for b in &names[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }
}
