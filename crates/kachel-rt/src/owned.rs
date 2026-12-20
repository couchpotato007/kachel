//! An owned value: its words, and the release of its heap pointers when it is dropped.

use crate::heap::{release, retain};
use crate::typeinfo::TypeInfo;
use crate::value_ops;
use crate::Layout;

/// The words of one value of a concrete type, owning one reference to each heap pointer word. The type says what the
/// words mean: it gives the layout, the release and the equality.
#[derive(Debug)]
pub struct Owned {
    words: Vec<u64>,
    info: &'static TypeInfo,
}

impl Owned {
    /// Takes ownership of `words`, whose pointer words (as marked by the layout of `info`) each hold one reference.
    pub fn new(words: Vec<u64>, info: &'static TypeInfo) -> Owned {
        assert_eq!(words.len(), info.layout().words(), "kachel-rt: the words do not match their layout");
        Owned { words, info }
    }

    pub fn words(&self) -> &[u64] {
        &self.words
    }

    /// The type of the value.
    pub fn info(&self) -> &'static TypeInfo {
        self.info
    }

    pub fn layout(&self) -> &Layout {
        self.info.layout()
    }

    /// Gives up the words without releasing them: the caller now owns the references they hold.
    pub fn into_words(mut self) -> Vec<u64> {
        std::mem::take(&mut self.words)
    }
}

impl Clone for Owned {
    /// A new reference to each heap pointer word: the clone owns references of its own.
    fn clone(&self) -> Owned {
        for (word, is_ptr) in self.words.iter().zip(self.info.layout().ptrs()) {
            if *is_ptr {
                // SAFETY: a pointer word of an `Owned` holds a live object; the clone takes the reference added here.
                unsafe { retain(*word) };
            }
        }
        Owned { words: self.words.clone(), info: self.info }
    }
}

impl PartialEq for Owned {
    /// Equal as the interpreter's `==` says for their type (`value_ops::eq`).
    fn eq(&self, other: &Owned) -> bool {
        self.info.ty() == other.info.ty() && value_ops::eq(self.info.ty(), &self.words, &other.words)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        release_pointers(&self.words, self.info.layout().ptrs());
    }
}

/// Releases the pointer words among `words`, as marked by `ptrs`. The caller gives up one reference for each of them.
pub fn release_pointers(words: &[u64], ptrs: &[bool]) {
    for (word, is_ptr) in words.iter().zip(ptrs) {
        if *is_ptr {
            // SAFETY: the caller gives up one reference it owns for each marked word, and each is released once here.
            unsafe { release(*word) };
        }
    }
}
