//! The raster of an SVG picture at the size it is shown (M7-11, ADR 0079). Each element keeps the raster it shows from
//! one frame to the next: while the size of the element glides, the last raster is stretched; a new one is made when
//! the size rests, or when a shown side is over twice the raster's side. A raster is freed when no frame shows it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use kachel_image::{Fit, Need, Picture, RasterTask, Source, State, Vector, Worker};

/// The side (device pixels) over which an SVG is rastered on the worker rather than on the frame (M7-12, ADR 0079).
const WORKER_SIDE: u32 = 512;

/// The rasters that the elements of one surface show. A raster is keyed by the element, the SVG it is of (by its
/// address) and how many paints of that SVG the element had before it in the frame: an element with two SVG paints, or
/// one SVG twice with other `fit`s, keeps each of them.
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
    /// Whether the rasters over `WORKER_SIDE` are made on the worker. Off, every raster is made in its frame: a frame
    /// that must be complete (`kachel render`, a headless run, a fake clock) has no later frame to take a worker's
    /// raster in.
    on_worker: bool,
    /// The worker of the surface for the rasters over `WORKER_SIDE`; it has no thread until its first request.
    worker: Option<Worker<RasterTask<Key>>>,
    /// The rasters asked of the worker and not yet back: the SVG, and the box it was asked for.
    pending: HashMap<Key, (Weak<Vector>, [f32; 2])>,
    /// The rasters the worker made that no frame has taken yet, with the box they were asked for.
    ready: HashMap<Key, (Weak<Vector>, [f32; 2], Arc<Picture>)>,
    /// The rasters the worker could not make: the last raster stays, and no other is asked while the element shows it.
    failed: HashSet<Key>,
    /// The keys asked of the worker in the frame being drawn: a frame that draws nothing for them still keeps them.
    asked: Vec<Key>,
    /// The pictures the painted frames need the program to read, by path, until `take_wants` (ADR 0091): the place of the
    /// path in the order they were first wanted, and how large.
    wants: HashMap<String, (usize, Need)>,
    /// Test only: the jobs asked of the worker, and the most jobs of one key in flight at a time.
    #[cfg(test)]
    requests: usize,
    #[cfg(test)]
    outstanding: HashMap<Key, usize>,
    #[cfg(test)]
    most_outstanding: usize,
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
    /// Rasters over `WORKER_SIDE` are made on a worker, as a surface on a display does (M7-12).
    pub(crate) fn with_worker(mut self) -> Rasters {
        self.on_worker = true;
        self
    }

    /// The same rasters setting, with no raster kept: the rasters of a tree that is opened again.
    pub(crate) fn emptied(self) -> Rasters {
        Rasters { on_worker: self.on_worker, ..Rasters::default() }
    }

    /// Test only: whether the rasters over `WORKER_SIDE` are made on a worker.
    #[cfg(test)]
    pub(crate) fn on_worker(&self) -> bool {
        self.on_worker
    }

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
        self.receive();
        let shown = [bx[2], bx[3]];
        let wanted = raster_size(shown, (vector.width, vector.height), fit, slice, device, element);
        let address = Arc::as_ptr(vector) as usize;
        let index = self.seen.entry((ident.clone(), address)).or_insert(0);
        let key: Key = (ident.clone(), address, *index);
        *index += 1;
        let current = self
            .kept
            .get(&key)
            .filter(|k| k.vector.upgrade().is_some_and(|v| Arc::ptr_eq(&v, vector)))
            .map(|k| (k.raster.clone(), reusable((k.raster.width, k.raster.height), k.shown, shown, wanted)));
        let raster = match current {
            Some((raster, true)) => {
                self.stretching |= (raster.width, raster.height) != wanted;
                raster
            }
            Some((raster, false)) if self.failed.contains(&key) => raster,
            _ if self.on_worker && (wanted.0 > WORKER_SIDE || wanted.1 > WORKER_SIDE) => {
                if let Some((picture, asked)) = self.take_ready(&key, vector) {
                    // A raster of the worker is taken at any size, as a kept one is: `reusable` says whether another is
                    // needed.
                    let size = (picture.width, picture.height);
                    if !reusable(size, asked, shown, wanted) {
                        self.ask(key.clone(), vector, shown, wanted);
                    }
                    self.stretching |= size != wanted;
                    picture
                } else {
                    self.ask(key.clone(), vector, shown, wanted);
                    // Until the worker's raster is back, the last one is drawn stretched. With none, the frame makes a
                    // small one itself: no side over `WORKER_SIDE`, so that the SVG is visible in its first frame.
                    let raster = match current {
                        Some((raster, _)) => raster,
                        None => {
                            let longest = wanted.0.max(wanted.1) as f32;
                            let k = WORKER_SIDE as f32 / longest;
                            let small = (
                                (wanted.0 as f32 * k).round().max(1.0) as u32,
                                (wanted.1 as f32 * k).round().max(1.0) as u32,
                            );
                            self.made += 1;
                            Arc::new(vector.raster(small.0, small.1)?)
                        }
                    };
                    self.stretching = true;
                    raster
                }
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

    /// The picture at `path` is shown as large as `need` says: when it is not read yet, or was kept smaller than that, the
    /// program is to read it.
    pub(crate) fn want(&mut self, path: &str, state: &State, need: Need) {
        let read = match state {
            State::Loading => true,
            State::Ready(Source::Raster(p)) => !need.is_met(p.full, (p.width, p.height)),
            State::Ready(Source::Vector(_)) | State::Failed(_) => false,
        };
        if read {
            let (place, most) =
                self.wants.get(path).map_or((self.wants.len(), need), |(place, known)| (*place, known.most(need)));
            self.wants.insert(path.to_string(), (place, most));
        }
    }

    /// What `want` noted since the last call, in the order the elements are drawn: the pictures are read and reported in it.
    pub(crate) fn take_wants(&mut self) -> Vec<(String, Need)> {
        let mut wants: Vec<_> = std::mem::take(&mut self.wants).into_iter().collect();
        wants.sort_by_key(|(_, (place, _))| *place);
        wants.into_iter().map(|(path, (_, need))| (path, need)).collect()
    }

    /// The end of a frame: what it showed is what the next frame keeps; the rasters of the elements it does not show
    /// are freed.
    pub(crate) fn finish_frame(&mut self) {
        self.kept = std::mem::take(&mut self.next);
        self.seen.clear();
        let asked = std::mem::take(&mut self.asked);
        // A pending raster stays pending until the worker's answer is taken (`receive`), shown or not: a second job for
        // its key would make the first answer the answer to the second request (#182). What the surface waits for is
        // only what the frame shows: a raster that no shown element waits for is given up, so the surface stops drawing
        // for it, and the others keep it drawing until they are back.
        let waited = self.pending.keys().any(|key| self.kept.contains_key(key) || asked.contains(key));
        self.ready.retain(|key, _| self.kept.contains_key(key));
        self.failed.retain(|key| self.kept.contains_key(key));
        self.stretched = std::mem::take(&mut self.stretching) || waited;
    }

    /// Takes the rasters the worker made since the last frame: each is kept for the element it was asked for, if its
    /// request is still pending.
    fn receive(&mut self) {
        let Some(worker) = self.worker.as_mut() else {
            return;
        };
        for done in worker.take_done() {
            #[cfg(test)]
            if let Some(n) = self.outstanding.get_mut(&done.key) {
                *n -= 1;
            }
            let Some((weak, asked)) = self.pending.remove(&done.key) else {
                continue;
            };
            if let Some(picture) = done.picture {
                self.made += 1;
                self.ready.insert(done.key, (weak, asked, Arc::new(picture)));
            } else {
                self.failed.insert(done.key);
            }
        }
    }

    /// The raster the worker made for `key` of `vector`, at any size, with the box it was asked for.
    fn take_ready(&mut self, key: &Key, vector: &Arc<Vector>) -> Option<(Arc<Picture>, [f32; 2])> {
        let (weak, _, _) = self.ready.get(key)?;
        if !weak.upgrade().is_some_and(|v| Arc::ptr_eq(&v, vector)) {
            return None;
        }
        let (_, asked, picture) = self.ready.remove(key)?;
        Some((picture, asked))
    }

    /// Asks the worker for the raster of `vector` in the box `shown` under `key`. At most one job of a key is in
    /// flight: while one is pending, no other is asked, whatever its size.
    fn ask(&mut self, key: Key, vector: &Arc<Vector>, shown: [f32; 2], wanted: (u32, u32)) {
        self.asked.push(key.clone());
        if self.pending.contains_key(&key) {
            return;
        }
        self.pending.insert(key.clone(), (Arc::downgrade(vector), shown));
        #[cfg(test)]
        {
            self.requests += 1;
            let n = self.outstanding.entry(key.clone()).or_insert(0);
            *n += 1;
            self.most_outstanding = self.most_outstanding.max(*n);
        }
        let task = RasterTask { key, vector: vector.clone(), size: wanted };
        self.worker.get_or_insert_with(Worker::new).request(task);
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

    /// Test only: the jobs asked of the worker, and the most jobs of one key that were in flight at a time.
    #[cfg(test)]
    pub(crate) fn jobs(&self) -> (usize, usize) {
        (self.requests, self.most_outstanding)
    }

    /// Waits for the worker's rasters that are asked for, for the tests: a frame after the wait takes them.
    #[cfg(test)]
    pub(crate) fn wait_pending(&mut self) {
        while !self.pending.is_empty() {
            let Some(worker) = self.worker.as_mut() else {
                break;
            };
            worker.wait_result();
            self.receive();
        }
    }
}

/// Whether a raster of `raster` size, made for the box `last`, can be shown again for the box `shown`: when it has the
/// wanted size, and while the box glides (`shown` is not `last`) stretched, until a wanted side is over twice the
/// raster's side.
fn reusable(raster: (u32, u32), last: [f32; 2], shown: [f32; 2], wanted: (u32, u32)) -> bool {
    let glides = last != shown;
    raster == wanted || (glides && wanted.0 <= 2 * raster.0 && wanted.1 <= 2 * raster.1)
}

/// The largest side of a raster in pixels. A bigger box, or a picture of a bigger natural size, is rastered smaller
/// and shown stretched to its box (M7-11).
const MAX_SIDE: f32 = 8192.0;

/// The size in device pixels of the raster that shows a picture of `natural` size (logical pixels, as the SVG declares
/// it), on a surface of `device` device pixels per logical pixel, the element scaled by `element`. With a `slice` the
/// picture at its natural size times both scales, since a slice is a length of the element; without one the size of the
/// drawn picture, which for `Cover` is the picture before the cut, and for `Stretch` the box. Each side is at least 1
/// pixel.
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

    /// A raster over 512 device pixels a side is made on the worker: the frame that asks for it draws nothing, and the
    /// raster is there, at its size, once the worker has made it. The surface keeps drawing until then.
    #[test]
    fn a_raster_over_512_device_pixels_is_made_on_the_worker() {
        let (mut rasters, vector) = (Rasters::default().with_worker(), vector());
        let first = rasters.of(&ident(), &vector, [0.0, 0.0, 600.0, 300.0], Fit::Stretch, 0.0, 1.0, 1.0);
        let first = first.expect("a small raster is drawn until the worker's is back");
        assert_eq!((first.width, first.height), (512, 256), "the frame's own raster, no side over 512 px");
        rasters.finish_frame();
        assert!(rasters.stretched(), "a frame waiting for the worker keeps the surface drawing");
        assert_eq!(rasters.made(), 1, "the frame made its own small raster, not the worker's");
        rasters.wait_pending();
        let made = rasters.of(&ident(), &vector, [0.0, 0.0, 600.0, 300.0], Fit::Stretch, 0.0, 1.0, 1.0);
        let made = made.expect("the raster the worker made");
        assert_eq!((made.width, made.height), (600, 300));
        assert_eq!(rasters.made(), 2, "the worker's raster is counted once");
        rasters.finish_frame();
        assert!(!rasters.stretched(), "a raster at rest stops the surface");
    }

    /// While the worker makes a raster of a glide, the last raster is drawn stretched; the new one replaces it when it
    /// is back.
    #[test]
    fn until_the_worker_is_back_the_last_raster_is_drawn_stretched() {
        let (mut rasters, vector) = (Rasters::default().with_worker(), vector());
        rasters.of(&ident(), &vector, [0.0, 0.0, 10.0, 10.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
        rasters.finish_frame();
        let glide = rasters.of(&ident(), &vector, [0.0, 0.0, 600.0, 300.0], Fit::Stretch, 0.0, 1.0, 1.0);
        let glide = glide.expect("the last raster, stretched");
        assert_eq!((glide.width, glide.height), (10, 10));
        rasters.finish_frame();
        assert!(rasters.stretched());
        rasters.wait_pending();
        let back =
            rasters.of(&ident(), &vector, [0.0, 0.0, 600.0, 300.0], Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
        assert_eq!((back.width, back.height), (600, 300));
    }

    /// A job still running keeps its entry when the frames after its request do not show its key: a request of the
    /// key then waits for the answer, and asks no second job (#182).
    #[test]
    fn a_running_job_keeps_its_entry_when_no_frame_shows_its_key() {
        let (mut rasters, vector) = (Rasters::default().with_worker(), vector());
        rasters.of(&ident(), &vector, [0.0, 0.0, 600.0, 300.0], Fit::Stretch, 0.0, 1.0, 1.0);
        rasters.finish_frame();
        rasters.finish_frame();
        assert_eq!(rasters.pending.len(), 1, "the job is still pending");
        assert!(!rasters.stretched(), "no element shows the raster, so the surface does not wait for it");
        rasters.of(&ident(), &vector, [0.0, 0.0, 600.0, 300.0], Fit::Stretch, 0.0, 1.0, 1.0);
        assert_eq!(rasters.jobs().0, 1, "the key waits for its answer: no second job is asked");
    }

    /// A1: a raster over 512 px whose worker job takes longer than one frame is there once the worker is back, even
    /// when three frames asked for it before. The second frame asks for the same raster again and must keep it pending.
    #[test]
    fn three_frames_before_the_worker_is_back_then_the_raster_is_there() {
        let (mut rasters, vector) = (Rasters::default().with_worker(), vector());
        for _ in 0..3 {
            let small = rasters.of(&ident(), &vector, [0.0, 0.0, 600.0, 300.0], Fit::Stretch, 0.0, 1.0, 1.0);
            assert!(small.is_some(), "the frame draws its own small raster");
            rasters.finish_frame();
            assert!(rasters.stretched(), "a frame waiting for the worker keeps the surface drawing");
        }
        rasters.wait_pending();
        let made = rasters.of(&ident(), &vector, [0.0, 0.0, 600.0, 300.0], Fit::Stretch, 0.0, 1.0, 1.0);
        let made = made.expect("the raster the worker made, after three frames");
        assert_eq!((made.width, made.height), (600, 300));
    }

    /// A2: a glide from 100 to 3000 px asks for few rasters, and never has two jobs for one key in flight: while the
    /// 1600 px raster is pending, the 3000 px box is drawn from the last raster, not from a second job.
    #[test]
    fn a_glide_from_100_to_3000_px_has_one_job_per_key() {
        let (mut rasters, vector) = (Rasters::default().with_worker(), vector());
        for size in [100.0, 200.0, 400.0, 800.0, 1600.0, 3000.0] {
            rasters.of(&ident(), &vector, [0.0, 0.0, size, size], Fit::Stretch, 0.0, 1.0, 1.0);
            rasters.finish_frame();
        }
        let (requests, most) = rasters.jobs();
        assert_eq!(most, 1, "one job of a key at a time, got {most} in flight");
        assert!(requests <= 2, "the glide asks for few rasters, got {requests}");
        rasters.wait_pending();
        rasters.of(&ident(), &vector, [0.0, 0.0, 3000.0, 3000.0], Fit::Stretch, 0.0, 1.0, 1.0);
        rasters.finish_frame();
        assert_eq!(rasters.jobs().1, 1, "the result that comes back is taken at any size");
    }

    /// A3: a fixed SVG over 512 px is visible in its first frame: with no raster to stretch, the frame makes a small
    /// one, no side over 512 px, and shows it stretched until the worker's raster is back.
    #[test]
    fn a_large_svg_is_visible_in_its_first_frame() {
        let (mut rasters, vector) = (Rasters::default().with_worker(), vector());
        let first = rasters.of(&ident(), &vector, [0.0, 0.0, 1200.0, 600.0], Fit::Stretch, 0.0, 1.0, 1.0);
        let first = first.expect("a raster in the first frame");
        assert_eq!((first.width, first.height), (512, 256), "scaled down, no side over 512 px");
        rasters.finish_frame();
        assert!(rasters.stretched(), "the frame shows the small raster until the worker's is back");
        rasters.wait_pending();
        let back = rasters.of(&ident(), &vector, [0.0, 0.0, 1200.0, 600.0], Fit::Stretch, 0.0, 1.0, 1.0);
        let back = back.expect("the worker's raster");
        assert_eq!((back.width, back.height), (1200, 600));
    }

    /// A4: a frame that must be complete makes its rasters itself: with the default `Rasters` (no worker, as in `kachel
    /// render`, a headless run and a fake clock) a large SVG is the whole raster at once, and no job is asked.
    #[test]
    fn a_frame_that_must_be_complete_makes_its_rasters_without_the_worker() {
        let (mut rasters, vector) = (Rasters::default(), vector());
        let whole = rasters.of(&ident(), &vector, [0.0, 0.0, 1200.0, 600.0], Fit::Stretch, 0.0, 1.0, 1.0);
        let whole = whole.expect("the whole raster");
        assert_eq!((whole.width, whole.height), (1200, 600));
        assert_eq!(rasters.jobs().0, 0, "no job is asked of the worker");
        rasters.finish_frame();
        assert!(!rasters.stretched(), "nothing is pending");
    }

    /// A raster that no frame shows any more is given up: the surface stops drawing for it.
    #[test]
    fn a_worker_raster_that_no_frame_shows_is_given_up() {
        let (mut rasters, vector) = (Rasters::default().with_worker(), vector());
        rasters.of(&ident(), &vector, [0.0, 0.0, 600.0, 300.0], Fit::Stretch, 0.0, 1.0, 1.0);
        rasters.finish_frame();
        assert!(rasters.stretched());
        rasters.finish_frame();
        assert!(!rasters.stretched(), "no element shows the raster, so nothing waits for it");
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

    /// A raster that the worker cannot make is asked for once: the last one stays, and the surface comes to rest.
    #[test]
    fn a_raster_the_worker_cannot_make_is_not_asked_for_again() {
        let (mut rasters, vector) = (Rasters { on_worker: true, ..Rasters::default() }, vector());
        let frame = |rasters: &mut Rasters| {
            let shown = [0.0, 0.0, 2000.0, 2000.0];
            let raster = rasters.of(&ident(), &vector, shown, Fit::Stretch, 0.0, 1.0, 1.0).expect("a raster");
            rasters.finish_frame();
            raster.width
        };
        assert_eq!(frame(&mut rasters), WORKER_SIDE);
        // As if the worker had posted that it failed.
        rasters.wait_pending();
        rasters.ready.clear();
        rasters.failed = rasters.kept.keys().cloned().collect();
        for _ in 0..3 {
            assert_eq!(frame(&mut rasters), WORKER_SIDE, "the small raster stays");
        }
        assert_eq!(rasters.jobs().0, 1, "one request");
        assert!(!rasters.stretched(), "the surface rests");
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
