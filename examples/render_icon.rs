//! Renders the app icon into an `.iconset` folder for `iconutil`, with the
//! transparent margin macOS app icons have. Used by `scripts/bundle.sh`:
//!
//! ```sh
//! cargo run --example render_icon -- assets/icon.svg target/AppIcon.iconset
//! ```

#![allow(clippy::disallowed_methods, reason = "it writes where it is told")]

use std::path::Path;

use objc2::AnyThread;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

/// Point sizes macOS asks for, each at 1x and 2x.
const SIZES: [usize; 5] = [16, 32, 128, 256, 512];

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(svg), Some(out)) = (args.next(), args.next()) else {
        eprintln!("Usage: render_icon ICON.svg OUTPUT.iconset");
        std::process::exit(2);
    };
    let image = NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(&svg))
        .unwrap_or_else(|| panic!("cannot read {svg}"));
    std::fs::create_dir_all(&out).expect("create the iconset folder");
    for points in SIZES {
        for scale in [1, 2] {
            let suffix = if scale == 2 { "@2x" } else { "" };
            let name = format!("icon_{points}x{points}{suffix}.png");
            render(&image, points * scale, &Path::new(&out).join(name));
        }
    }
}

fn render(image: &NSImage, pixels: usize, path: &Path) {
    let size = pixels as isize;
    // SAFETY: a null plane pointer makes the rep allocate its own buffer, and
    // the sample layout (8-bit RGBA, interleaved) is a valid combination.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            size,
            size,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }
    .expect("allocate bitmap");
    let context =
        NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep).expect("bitmap context");
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    // Apple's icon grid: the shape fills 824 of 1024 points.
    let margin = pixels as f64 * 100.0 / 1024.0;
    let side = pixels as f64 - 2.0 * margin;
    image.drawInRect(NSRect::new(
        NSPoint::new(margin, margin),
        NSSize::new(side, side),
    ));
    NSGraphicsContext::restoreGraphicsState_class();
    // SAFETY: an empty property dictionary is valid for PNG.
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .expect("encode PNG");
    std::fs::write(path, png.to_vec()).expect("write PNG");
}
