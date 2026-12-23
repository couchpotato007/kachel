//! The raster of an SVG picture at the size it is shown (M7-11, ADR 0079). Each element keeps the raster it shows from
//! one frame to the next: while the size of the element glides, the last raster is stretched; a new one is made when
//! the size rests, or when a shown side is over twice the raster's side. A raster is freed when no frame shows it.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use kachel_image::{Fit, Picture, Vector};

/// The rasters that the elements of one surface show. A raster is keyed by the element, the SVG it is of (by its address)
/// and how many paints of that SVG the element had before it in the frame: an element with two SVG paints, or one SVG
/// twice with other `fit`s, keeps each of them.
#[derive(Default)]
pub(crate) struct Rasters {
    /// What the paints showed in the last frame.
    kept: HashMap<Key, Kept>,
    /// What the paints show in the frame being drawn; it becomes `kept` at `finish_frame`.
    next: HashMap<Key, Kept>,
    /// How many paints of each SVG each element has drawn so far in this frame.
    seen: HashMap<(Arc<str>, usize), usize>,
    /// How many rasters were made on this surface, for the tests of the render side.
    made: usize,
    /// Whether an element of the frame being drawn shows a stretched raster.
    stretching: bool,
    /// Whether an element of the last frame shown showed a stretched raster: the surface keeps drawing until the size
    /// rests and the raster is made again.
    stretched: bool,
}

/// The identity of a raster: the element, the address of its SVG, and the index of the paint among the paints of that SVG
/// in the element.
type Key = (Arc<str>, usize, usize);

/// A raster an element shows: the SVG it is of (weakly, so that a picture no list holds is freed), the size of the box
/// it was shown in (logical pixels) and the raster.
struct Kept {
    vector: Weak<Vector>,
    shown: [f32; 2],
    raster: Arc<Picture>,
}

impl Rasters {
    /// The raster of `vector` for the element `ident`, which is shown in the box `bx` (`[x, y, w, h]`, logical pixels)
    /// with `fit` and `slice`, on a surface of `device` device pixels per logical pixel, with the element scaled by
    /// `element`. None when no raster of that size exists.
    pub(crate) fn of(
        &mut self,
        ident: &Arc<str>,
        vector: &Arc<Vector>,
        bx: [f32; 4],
        fit: Fit,
        slice: f32,
        device: f32,
        element: f32,
    ) -> Option<Arc<Picture>> {
        let shown = [bx[2], bx[3]];
        let wanted = raster_size(shown, (vector.width, vector.height), fit, slice, device, element);
        let address = Arc::as_ptr(vector) as usize;
        let index = self.seen.entry((ident.clone(), address)).or_insert(0);
        let key: Key = (ident.clone(), address, *index);
        *index += 1;
        let kept = self.kept.get(&key).filter(|k| k.vector.upgrade().is_some_and(|v| Arc::ptr_eq(&v, vector)));
        let raster = match kept {
            Some(kept) if reusable(kept, shown, wanted) => {
                self.stretching |= (kept.raster.width, kept.raster.height) != wanted;
                kept.raster.clone()
            }
            _ => {
                self.made += 1;
                Arc::new(vector.raster(wanted.0, wanted.1)?)
            }
        };
        let kept = Kept { vector: Arc::downgrade(vector), shown, raster: raster.clone() };
        self.next.insert(key, kept);
        Some(raster)
    }

    /// The end of a frame: what it showed is what the next frame keeps; the rasters of the elements it does not show
    /// are freed.
    pub(crate) fn finish_frame(&mut self) {
        self.kept = std::mem::take(&mut self.next);
        self.seen.clear();
        self.stretched = std::mem::take(&mut self.stretching);
    }

    /// Whether the last frame shown stretched a raster, so that another frame at rest has to make it again.
    pub(crate) fn stretched(&self) -> bool {
        self.stretched
    }

    /// How many rasters were made on this surface.
    #[cfg(test)]
    pub(crate) fn made(&self) -> usize {
        self.made
    }
}

/// Whether the raster of the last frame can be shown again: when it has the wanted size, and while the box glides
/// (`shown` is not the box of the last frame) stretched, until a wanted side is over twice the raster's side.
fn reusable(kept: &Kept, shown: [f32; 2], wanted: (u32, u32)) -> bool {
    let raster = (kept.raster.width, kept.raster.height);
    let glides = kept.shown != shown;
    raster == wanted || (glides && wanted.0 <= 2 * raster.0 && wanted.1 <= 2 * raster.1)
}

/// The size in device pixels of the raster that shows a picture of `natural` size (logical pixels, as the SVG declares
/// it), on a surface of `device` device pixels per logical pixel, the element scaled by `element`. With a `slice` the
/// picture at its natural size times both scales, since a slice is a length of the element; without one the size of the
/// drawn picture, which for `Cover` is the picture before the cut, and for `Stretch` the box. Each side is at least 1
/// pixel.
/// The largest side of a raster in pixels. A bigger box, or a picture of a bigger natural size, is rastered smaller
/// and shown stretched to its box (M7-11).
const MAX_SIDE: f32 = 8192.0;

fn raster_size(shown: [f32; 2], natural: (f32, f32), fit: Fit, slice: f32, device: f32, element: f32) -> (u32, u32) {
    let [w, h] = shown;
    let (nw, nh) = natural;
    let (x, y) = if slice > 0.0 {
        (nw * device * element, nh * device * element)
    } else {
        match fit {
            Fit::Stretch => (w * device, h * device),
            Fit::Contain => {
                let k = (w / nw).min(h / nh) * device;
                (nw * k, nh * k)
            }
            Fit::Cover => {
                let k = (w / nw).max(h / nh) * device;
                (nw * k, nh * k)
            }
        }
    };
    // No side is over `MAX_SIDE`: both are scaled by one factor, so the picture keeps its proportions in the raster.
    let longest = x.max(y);
    let (x, y) = if longest > MAX_SIDE { (x * MAX_SIDE / longest, y * MAX_SIDE / longest) } else { (x, y) };
    (x.round().max(1.0) as u32, y.round().max(1.0) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;

    fn vector() -> Arc<Vector> {
        match kachel_image::decode(SQUARE) {
            Ok(kachel_image::Source::Vector(v)) => v,
            other => panic!("an SVG is a vector, got {other:?}"),
        }
    }

    fn ident() -> Arc<str> {
        Arc::from("picture")
    }

    /// A second SVG, a red circle of 20 x 20 units, different from `vector`.
    fn other_vector() -> Arc<Vector> {
        let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><circle cx="10" cy="10" r="8" fill="red"/></svg>"#;
        match kachel_image::decode(bytes) {
            Ok(kachel_image::Source::Vector(v)) => v,
            other => panic!("an SVG is a vector, got {other:?}"),
        }
    }

    /// The box of 40 x 20 logical pixels, at the origin.
    const WIDE: [f32; 4] = [0.0, 0.0, 40.0, 20.0];

    /// No side of a raster is over `MAX_SIDE`: a box of 9000 x 4500 pixels is made 8192 x 4096, both sides by the same
    /// factor, so the picture is stretched to its box in the same way as before.
    #[test]
    fn a_raster_is_capped_at_the_max_side_by_one_factor() {
        let natural = (10.0, 10.0);
        let size = raster_size([9000.0, 4500.0], natural, Fit::Stretch, 0.0, 1.0, 1.0);
        assert_eq!(size, (8192, 4096));
        let size = raster_size([9000.0, 4500.0], natural, Fit::Cover, 0.0, 1.0, 1.0);
        assert_eq!(size, (8192, 8192), "Cover of a square picture is square, cut to the box");
        let size = raster_size([20000.0, 20000.0], (20000.0, 10000.0), Fit::Contain, 0.0, 1.0, 1.0);
        assert_eq!(size, (8192, 4096), "a contained picture over the cap is capped the same way");
        let size = raster_size([10.0, 10.0], (20000.0, 10000.0), Fit::Stretch, 4.0, 1.0, 1.0);
        assert_eq!(size, (8192, 4096), "a slice's natural size is capped too");
    }

    /// Two SVGs shown by one element (a stack) keep one raster each: frames that show both make no raster again.
    #[test]
    fn two_svgs_of_one_element_keep_a_raster_each() {
        let (mut rasters, a, b) = (Rasters::default(), vector(), other_vector());
        for _ in 0..3 {
            rasters.of(&ident(), &a, WIDE, Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
            rasters.of(&ident(), &b, WIDE, Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
            rasters.finish_frame();
        }
        assert_eq!(rasters.made(), 2, "one raster of each SVG, made once");
    }

    /// The same SVG twice in one element, with `Contain` and with `Cover`, keeps each raster: they differ in size, so
    /// one would undo the other every frame.
    #[test]
    fn the_same_svg_with_contain_and_cover_keeps_each_raster() {
        let (mut rasters, a) = (Rasters::default(), vector());
        for _ in 0..3 {
            let contain = rasters.of(&ident(), &a, WIDE, Fit::Contain, 0.0, 1.0, 1.0).expect("a raster");
            let cover = rasters.of(&ident(), &a, WIDE, Fit::Cover, 0.0, 1.0, 1.0).expect("a raster");
            assert_eq!((contain.width, contain.height), (20, 20));
            assert_eq!((cover.width, cover.height), (40, 40));
            rasters.finish_frame();
        }
        assert_eq!(rasters.made(), 2, "each raster is made once, at its own size");
    }

    /// A cross-fade from one SVG to another: while both are shown each keeps its raster, and when one is no longer shown
    /// its raster is freed, so showing it again makes a new one.
    #[test]
    fn a_cross_fade_between_two_svgs_makes_one_raster_each() {
        let (mut rasters, a, b) = (Rasters::default(), vector(), other_vector());
        let show = |rasters: &mut Rasters, pictures: &[&Arc<Vector>]| {
            for picture in pictures {
                rasters.of(&ident(), picture, WIDE, Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
            }
            rasters.finish_frame();
        };
        for _ in 0..3 {
            show(&mut rasters, &[&a]);
        }
        for _ in 0..3 {
            show(&mut rasters, &[&a, &b]);
        }
        for _ in 0..3 {
            show(&mut rasters, &[&b]);
        }
        assert_eq!(rasters.made(), 2, "A and B are rastered once each during the fade");
        show(&mut rasters, &[&a]);
        assert_eq!(rasters.made(), 3, "A was freed when no frame showed it, so it is made again");
    }

    /// The raster is the box at the scale: a box of 40 x 20 logical pixels on a surface of scale 2 is 80 x 40 pixels.
    #[test]
    fn stretch_is_the_box_in_device_pixels() {
        assert_eq!(raster_size([40.0, 20.0], (10.0, 10.0), Fit::Stretch, 0.0, 2.0, 1.0), (80, 40));
    }

    /// Contain is the picture's natural size times its scale to fit the box: a 10 x 10 picture in 40 x 20 is 20 x 20.
    #[test]
    fn contain_is_the_fitted_picture() {
        assert_eq!(raster_size([40.0, 20.0], (10.0, 10.0), Fit::Contain, 0.0, 1.0, 1.0), (20, 20));
    }

    /// Cover is the picture before the cut: a 10 x 10 picture covering 40 x 20 is 40 x 40 at scale 1.
    #[test]
    fn cover_is_the_picture_before_the_cut() {
        assert_eq!(raster_size([40.0, 20.0], (10.0, 10.0), Fit::Cover, 0.0, 1.0, 1.0), (40, 40));
    }

    /// A slice takes the natural size times the device and element scales, whatever the box and `fit`.
    #[test]
    fn a_slice_is_the_natural_size_times_the_scale() {
        assert_eq!(raster_size([40.0, 20.0], (10.0, 6.0), Fit::Stretch, 2.0, 2.0, 1.0), (20, 12));
    }

    /// At rest the same box keeps the raster when it has the wanted size, and a new size makes a new one.
    #[test]
    fn a_raster_at_rest_is_kept_and_remade_at_a_new_size() {
        let (mut rasters, vector) = (Rasters::default(), vector());
        let first =
            rasters.of(&ident(), &vector, [0.0, 0.0, 10.0, 10.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
        rasters.finish_frame();
        let kept =
            rasters.of(&ident(), &vector, [0.0, 0.0, 10.0, 10.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
        assert!(Arc::ptr_eq(&first, &kept), "the same box at rest keeps its raster");
        assert_eq!(rasters.made(), 1);
        rasters.finish_frame();
        // The first frame of a new size is a glide: the raster is stretched, not made again.
        let glide =
            rasters.of(&ident(), &vector, [0.0, 0.0, 20.0, 10.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
        assert_eq!((glide.width, glide.height), (10, 10));
        assert_eq!(rasters.made(), 1);
        rasters.finish_frame();
        // The same new size on the next frame is at rest: its raster is made at that size.
        let resized =
            rasters.of(&ident(), &vector, [0.0, 0.0, 20.0, 10.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
        assert_eq!((resized.width, resized.height), (20, 10));
        assert_eq!(rasters.made(), 2, "a size at rest is made at that size");
    }

    /// A glide is stretched: a side that grows to twice the raster's side is not reached while it grows less, and is
    /// remade once it is over twice.
    #[test]
    fn a_glide_keeps_the_raster_until_a_side_is_over_twice_its_side() {
        let (mut rasters, vector) = (Rasters::default(), vector());
        rasters.of(&ident(), &vector, [0.0, 0.0, 10.0, 10.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
        rasters.finish_frame();
        // Each frame of the glide shows a new box size, so it is not at rest.
        for width in [12.0, 15.0, 20.0] {
            rasters.of(&ident(), &vector, [0.0, 0.0, width, 10.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
            rasters.finish_frame();
        }
        assert_eq!(rasters.made(), 1, "twice the side is not over the raster's side");
        rasters.of(&ident(), &vector, [0.0, 0.0, 21.0, 10.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
        assert_eq!(rasters.made(), 2, "a side over twice the raster's side is made again");
    }

    /// What counts in a glide is the size of the drawn picture, not of the box: slices keep the natural size and
    /// `Contain` the height of the box, so a box that only gets wider needs one raster, however wide it is.
    #[test]
    fn a_box_that_glides_wider_keeps_the_raster_of_slices_and_of_contain() {
        for (fit, slice) in [(Fit::Stretch, 2.0), (Fit::Contain, 0.0)] {
            let (mut rasters, vector) = (Rasters::default(), vector());
            for width in [50.0, 100.0, 200.0, 201.0] {
                rasters.of(&ident(), &vector, [0.0, 0.0, width, 10.0], fit, slice, 1.0, 1.0).expect("a raster");
                rasters.finish_frame();
            }
            assert_eq!(rasters.made(), 1, "{fit:?} with a slice of {slice}");
            assert!(!rasters.stretched(), "the raster has the wanted size already");
        }
    }

    /// A raster of an element that is not shown any more is freed: the next frame keeps nothing of it.
    #[test]
    fn a_raster_of_an_element_not_shown_is_not_kept() {
        let (mut rasters, vector) = (Rasters::default(), vector());
        rasters.of(&ident(), &vector, [0.0, 0.0, 10.0, 10.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
        rasters.finish_frame();
        rasters.finish_frame();
        rasters.of(&ident(), &vector, [0.0, 0.0, 10.0, 10.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
        assert_eq!(rasters.made(), 2, "the element was not shown in the frame before");
    }
}
