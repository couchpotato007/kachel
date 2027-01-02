//! The raster of an SVG for the render side (M7-12, ADR 0079): a task for the worker of the surface, which makes the
//! raster of the vector at the size it is shown and its mip levels. The task is posted back with the key it was asked
//! with.

use std::sync::Arc;

use crate::worker::Task;
use crate::{mip_levels_below, Picture, Vector};

/// A raster that the worker made: the key it was asked with, the size it was asked for, and the picture with its mip
/// levels (None when the size has no pixmap, or the raster failed).
#[derive(Debug)]
pub struct Rastered<K> {
    pub key: K,
    pub size: (u32, u32),
    pub picture: Option<Picture>,
}

/// The raster of `vector` at `size` pixels, for the element `key`.
pub struct RasterTask<K> {
    pub key: K,
    pub vector: Arc<Vector>,
    pub size: (u32, u32),
}

impl<K: Clone + Send + 'static> Task for RasterTask<K> {
    type Output = Rastered<K>;

    fn run(&self) -> Rastered<K> {
        let (width, height) = self.size;
        let mut picture = self.vector.raster(width, height);
        if let Some(made) = picture.as_mut() {
            made.mips = mip_levels_below(made.width, made.height, &made.pixels);
        }
        Rastered { key: self.key.clone(), size: self.size, picture }
    }

    /// A raster that panics is no picture: the element draws nothing for it, and the surface goes on.
    fn failed(&self, _reason: String) -> Rastered<K> {
        Rastered { key: self.key.clone(), size: self.size, picture: None }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::worker::Worker;
    use crate::Source;

    const SQUARE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;

    fn vector() -> Arc<Vector> {
        match crate::decode(SQUARE) {
            Ok(Source::Vector(v)) => v,
            other => panic!("an SVG is a vector, got {other:?}"),
        }
    }

    /// The raster is made on the worker and posted with its key and size; the picture comes with its mip levels.
    #[test]
    fn a_raster_task_posts_its_key_size_and_picture_with_its_mip_levels() {
        let mut worker: Worker<RasterTask<u32>> = Worker::new();
        worker.request(RasterTask { key: 7, vector: vector(), size: (600, 300) });
        worker.wait_result();
        let done = worker.take_done();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].key, 7);
        assert_eq!(done[0].size, (600, 300));
        let picture = done[0].picture.as_ref().expect("a picture");
        assert_eq!((picture.width, picture.height), (600, 300));
        assert_eq!(picture.pixels, [255, 0, 0, 255].repeat(600 * 300), "the square stretched over the whole raster");
        assert_eq!(picture.mips, crate::mip_levels(600, 300, &picture.pixels)[1..], "the levels below the picture");
    }

    /// A size without pixels is posted as a result with no picture, so that the render side does not wait for it
    /// forever.
    #[test]
    fn a_size_without_pixels_is_posted_without_a_picture() {
        let mut worker: Worker<RasterTask<u32>> = Worker::new();
        worker.request(RasterTask { key: 9, vector: vector(), size: (0, 5) });
        worker.wait_result();
        let done = worker.take_done();
        assert_eq!(done[0].key, 9);
        assert!(done[0].picture.is_none());
    }

    /// A6: `wait_result` blocks until the result of a task in flight is there, and returns at once when none is.
    #[test]
    fn wait_result_blocks_for_a_task_in_flight_and_not_otherwise() {
        struct Slow;
        impl Task for Slow {
            type Output = Instant;
            fn run(&self) -> Instant {
                std::thread::sleep(Duration::from_millis(200));
                Instant::now()
            }
            fn failed(&self, _reason: String) -> Instant {
                Instant::now()
            }
        }
        let mut worker: Worker<Slow> = Worker::new();
        let started = Instant::now();
        worker.wait_result();
        assert!(started.elapsed() < Duration::from_millis(100), "nothing is in flight: no wait");
        worker.request(Slow);
        worker.wait_result();
        assert!(started.elapsed() >= Duration::from_millis(200), "the wait ends with the result, not before");
        assert_eq!(worker.take_done().len(), 1);
    }
}
