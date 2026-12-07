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

/// What's said about the layout of the rows a source delivers, before anyone
/// has looked at the pixels.
///
/// A claim holds the transform that was stated, one of the eight.
/// `SPA_META_VideoTransform` is documented as the transformation that was
/// applied to the buffer. Whether a consumer undoes the stated transform, with
/// its [`inverse`](FrameTransform::inverse), or applies it to show the picture
/// upright is left to the consumer; for the two flips it's the same, since
/// each is its own inverse.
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
    /// The producer states nothing, and something else says what it does.
    /// Build it with [`known_by_capability`](Self::known_by_capability) or
    /// [`calibrated`](Self::calibrated): Those are the two bases a `Known`
    /// claim rests on.
    Known {
        /// The transform the claim states.
        transform: FrameTransform,
        /// What says so: [`Basis::Capability`] or [`Basis::Calibrated`].
        basis: Basis,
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
            basis: Basis::Capability,
        }
    }

    /// A claim from a calibration, in which a known picture was shown and
    /// found in the capture.
    pub fn calibrated(transform: FrameTransform) -> Self {
        Self::Known {
            transform,
            basis: Basis::Calibrated,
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
            Self::Known { basis, .. } => basis,
            Self::Unknown => Basis::Unjudged,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_constructor_rejects_other_bases() {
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
