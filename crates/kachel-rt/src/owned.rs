//! An owned value: its words, and the release of its heap pointers when it is dropped.

use kachel_sema::Ty;

use crate::heap::{array_len, array_words, boxed_words, release, retain, variant_tag};
use crate::typeinfo::{type_info, Installed, TypeInfo};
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

    /// The parts of a tuple or record value, in order, each owning its own references. A boxed aggregate is read from its
    /// object. Each part has the type of its item.
    pub fn parts(&self) -> Vec<Owned> {
        let items: Vec<Ty> = match resolve(self.info.ty()) {
            Ty::Tuple(items) => items.clone(),
            Ty::Record(fields, None) => fields.iter().map(|(_, t)| t.clone()).collect(),
            other => panic!("kachel-rt: a value of {other} has no parts"),
        };
        let body: &[u64] = if Layout::is_boxed_aggregate(self.info.ty(), &Installed) {
            // SAFETY: a boxed aggregate's one word is a live object that `self` keeps alive.
            unsafe { boxed_words(self.words[0]) }
        } else {
            &self.words
        };
        let mut pos = 0;
        items
            .iter()
            .map(|ty| {
                let info = type_info(ty);
                let n = info.layout().words();
                let part = share(&body[pos..pos + n], info);
                pos += n;
                part
            })
            .collect()
    }

    /// The elements of an array value, each owning its own references.
    pub fn elements(&self) -> Vec<Owned> {
        let Ty::Array(elem) = resolve(self.info.ty()) else {
            panic!("kachel-rt: a value of {} has no elements", self.info.ty());
        };
        let info = type_info(elem);
        let w = info.layout().words();
        let p = self.words[0];
        // SAFETY: `p` is the live array object that `self` keeps alive, and its buffer holds `len` elements of `w` words.
        let (len, all) = unsafe { (array_len(p), array_words(p)) };
        (0..len).map(|i| share(&all[i * w..(i + 1) * w], info)).collect()
    }

    /// The tag of an enum value: its word, or the tag of its variant object when the enum has a payload somewhere.
    pub fn tag(&self) -> u64 {
        if self.layout().ptrs()[0] {
            // SAFETY: a pointer word of an enum value is a live variant object that `self` keeps alive.
            unsafe { variant_tag(self.words[0]) }
        } else {
            self.words[0]
        }
    }
}

/// A value of `info` whose words are borrowed from another value: its pointer words gain a reference of their own.
fn share(words: &[u64], info: &'static TypeInfo) -> Owned {
    for (word, is_ptr) in words.iter().zip(info.layout().ptrs()) {
        if *is_ptr {
            // SAFETY: a pointer word of a borrowed value is a live object, and the new value takes the reference added here.
            unsafe { retain(*word) };
        }
    }
    Owned::new(words.to_vec(), info)
}

/// The type behind aliases: the one whose shape the words follow.
fn resolve(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => resolve(ty),
        _ => ty,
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
