//! An owned value: its words, and the release of its heap pointers when it is dropped.

use crate::heap::release;
use crate::Layout;

/// The words of one value, owning one reference to each heap pointer word.
#[derive(Debug)]
pub struct Owned {
    words: Vec<u64>,
    layout: Layout,
}

impl Owned {
    /// Takes ownership of `words`, whose pointer words (as marked by `layout`) each hold one reference.
    pub fn new(words: Vec<u64>, layout: Layout) -> Owned {
        assert_eq!(words.len(), layout.words(), "kachel-rt: the words do not match their layout");
        Owned { words, layout }
    }

    pub fn words(&self) -> &[u64] {
        &self.words
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Gives up the words without releasing them: the caller now owns the references they hold.
    pub fn into_words(mut self) -> Vec<u64> {
        std::mem::take(&mut self.words)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        for (word, is_ptr) in self.words.iter().zip(self.layout.ptrs()) {
            if *is_ptr {
                // SAFETY: a pointer word of an `Owned` holds one reference we own, and it is released exactly once here.
                unsafe { release(*word) };
            }
        }
    }
}
