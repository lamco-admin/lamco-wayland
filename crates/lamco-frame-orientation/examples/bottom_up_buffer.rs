//! A producer states that its rows run bottom-up. Work out the correction that
//! makes the picture upright and where a rectangle of the stored rows ends up.
//!
//! Run with `cargo run -p lamco-frame-orientation --example bottom_up_buffer`.

use lamco_frame_orientation::{FrameTransform, OrientationClaim, PictureRect};

fn main() {
    let (width, height) = (1920, 1080);

    // Transform metadata 6 (`flipped_180`): The rows run bottom-up.
    let claim = FrameTransform::from_wl_code(6).map_or(OrientationClaim::Unknown, OrientationClaim::Declared);
    let Some(stated) = claim.transform() else {
        println!("The producer said nothing, which isn't a claim of upright.");
        return;
    };
    let correction = stated.inverse();
    println!("claim: {claim:?}, resting on {}", claim.basis().name());
    println!("correction: {correction:?}, named {}", correction.config_name());

    // The transform was declared, so the producer's damage moves with the pixels.
    let top_strip = PictureRect {
        x: 0,
        y: 0,
        width,
        height: 40,
    };
    let moved = correction.map_rect(top_strip, width, height);
    println!("damage {top_strip:?} in the stored rows is {moved:?} in the upright picture");

    // A declared rotation is corrected the same way, by its inverse.
    for code in [1, 3, 5, 7] {
        if let Some(rotated) = FrameTransform::from_wl_code(code) {
            println!("declared {rotated:?} is corrected by {:?}", rotated.inverse());
        }
    }
}
