//! An owned value: its words, and the release of its heap pointers when it is dropped.

use kachel_sema::Ty;

use crate::build;
use crate::heap::{
    array_copy, array_len, array_new, array_push, array_set, array_words, boxed_set, boxed_words, closure_env,
    descriptor_of, is_unique, map_entries, map_new, release, retain, variant_payload, variant_tag, Part,
};
use crate::subst::{self, Subst};
use crate::typeinfo::{enum_types, type_info, Installed, TypeInfo};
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
        let body = self.body();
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

    /// The item at `index` of a tuple, or the field at position `index` of a record (in label order), owning its own
    /// references.
    pub fn item(&self, index: usize) -> Owned {
        let (offset, info) = locate(self.info.ty(), index);
        share(&self.body()[offset..offset + info.layout().words()], info)
    }

    /// The field `label` of a record, owning its own references.
    pub fn field(&self, label: &str) -> Owned {
        self.item(index_of(self.info.ty(), label))
    }

    /// The swizzle `letters` of this vector (ADR 0084): a `float` for one letter, a vector of their components for two
    /// to four.
    pub fn swizzle(&self, letters: &str) -> Owned {
        let body = self.body();
        let words: Vec<u64> = letters
            .chars()
            .map(|c| body[COMPONENTS.iter().position(|x| x.starts_with(c)).expect("sema checks the components")])
            .collect();
        let ty = if words.len() == 1 { Ty::Float } else { Ty::Vec(words.len() as u8) };
        Owned::new(words, type_info(&ty))
    }

    /// The record with its field `label` replaced by `value`, which has the field's type. An unshared record is changed
    /// in place (its object, when boxed); a shared one is copied, and the other holders keep the old values.
    pub fn with_field(self, label: &str, value: Owned) -> Owned {
        let info = self.info;
        let index = index_of(info.ty(), label);
        let (offset, field) = locate(info.ty(), index);
        assert_eq!(value.info().ty(), field.ty(), "kachel-rt: the field `{label}` has another type");
        let n = field.layout().words();
        let new = value.into_words();
        if !Layout::is_boxed_aggregate(info.ty(), &Installed) {
            let mut words = self.into_words();
            release_pointers(&words[offset..offset + n], field.layout().ptrs());
            words[offset..offset + n].copy_from_slice(&new);
            return Owned::new(words, info);
        }
        let p = self.words[0];
        // SAFETY: `p` is the live object that `self` keeps alive.
        if unsafe { is_unique(p) } {
            // SAFETY: as above; the old field's references are released before its words are replaced.
            unsafe {
                release_pointers(&boxed_words(p)[offset..offset + n], field.layout().ptrs());
                boxed_set(p, offset, &new);
            }
            return self;
        }
        let mut parts = self.parts();
        parts[index] = Owned::new(new, field);
        let fields: Vec<(&str, Vec<u64>)> =
            labels(info.ty()).into_iter().zip(parts.into_iter().map(Owned::into_words)).collect();
        Owned::new(build::record(info, fields), info)
    }

    /// The words of the body of a tuple or record: its own words, or the words of its object when it is boxed.
    fn body(&self) -> &[u64] {
        if Layout::is_boxed_aggregate(self.info.ty(), &Installed) {
            // SAFETY: a boxed aggregate's one word is a live object that `self` keeps alive.
            unsafe { boxed_words(self.words[0]) }
        } else {
            &self.words
        }
    }

    /// The captured values of a closure value, in order, each owning its own references: the environment of its closure
    /// object, typed by the object's descriptor.
    pub fn captures(&self) -> Vec<Owned> {
        let p = self.words[0];
        // SAFETY: `p` is the live closure object that `self` keeps alive; its environment and descriptor are read in order.
        let (env, parts) = unsafe { (closure_env(p), descriptor_of(p).parts()) };
        let mut pos = 0;
        parts
            .iter()
            .map(|ty| {
                let info = type_info(ty);
                let n = info.layout().words();
                let part = share(&env[pos..pos + n], info);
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

    /// The payload of an enum value, each part owning its own references: the parts of its variant object, read from
    /// the object's description. A fieldless variant, or an enum without payloads, has none.
    pub fn payload(&self) -> Vec<Owned> {
        if !self.layout().ptrs()[0] {
            return Vec::new();
        }
        let p = self.words[0];
        // SAFETY: a pointer word of an enum value is a live variant object that `self` keeps alive, and its description
        // and payload words live as long as it does.
        let (parts, words) = unsafe { (descriptor_of(p).parts(), variant_payload(p)) };
        let mut pos = 0;
        parts
            .iter()
            .map(|ty| {
                let info = type_info(ty);
                let n = info.layout().words();
                let part = share(&words[pos..pos + n], info);
                pos += n;
                part
            })
            .collect()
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

    /// The number of elements of an array value.
    pub fn array_len(&self) -> usize {
        // SAFETY: the one word of an array value is a live array object that `self` keeps alive.
        unsafe { array_len(self.words[0]) }
    }

    /// Element `i` of an array value, owning its own references. `i` must be below `array_len`.
    pub fn element(&self, i: usize) -> Owned {
        let info = self.elem_info();
        let w = info.layout().words();
        // SAFETY: the array object is live while `self` is, and `i` is below its length (the caller checks it).
        let all = unsafe { array_words(self.words[0]) };
        share(&all[i * w..(i + 1) * w], info)
    }

    /// The bounds of a range value: its first integer and the integer it stops before.
    pub fn range(&self) -> (i64, i64) {
        assert!(
            matches!(resolve(self.info.ty()), Ty::Range),
            "kachel-rt: a value of {} is not a range",
            self.info.ty()
        );
        (self.words[0] as i64, self.words[1] as i64)
    }

    /// The number of entries of a map value.
    pub fn map_len(&self) -> usize {
        // SAFETY: the one word of a map value is a live map object that `self` keeps alive.
        unsafe { map_entries(self.words[0]) }.len()
    }

    /// Entry `n` of a map value, as the tuple of its key and its value (each owning its own references). `n` must be
    /// below `map_len`. Entries are in insertion order.
    pub fn map_item(&self, n: usize) -> Owned {
        let Ty::Map(key_ty, value_ty) = resolve(self.info.ty()) else {
            panic!("kachel-rt: a value of {} is not a map", self.info.ty());
        };
        let (key_info, value_info) = (type_info(key_ty), type_info(value_ty));
        // SAFETY: the map object is live while `self` is, and `n` is below its entry count.
        let (key_words, value_words) = unsafe { &map_entries(self.words[0])[n] };
        let key = share(key_words, key_info);
        let value = share(value_words, value_info);
        let info = type_info(&Ty::Tuple(vec![key_ty.as_ref().clone(), value_ty.as_ref().clone()]));
        Owned::new(build::tuple(info, vec![key.into_words(), value.into_words()]), info)
    }

    /// The array with `item` appended. An unshared array grows in place; a shared one is copied first, and the other
    /// holders keep the old elements.
    pub fn push(self, item: Owned) -> Owned {
        let info = self.info;
        assert_eq!(item.info().ty(), self.elem_info().ty(), "kachel-rt: an element has another type");
        let p = self.words[0];
        let words = item.into_words();
        // SAFETY: `p` is the live array that `self` keeps alive; a unique array has no other holder to see the change.
        if unsafe { is_unique(p) } {
            unsafe { array_push(p, &words) };
            return self;
        }
        // SAFETY: `p` is live; the copy takes the references the copy's elements hold.
        let copy = unsafe { array_copy(p) };
        drop(self);
        // SAFETY: `copy` is a fresh array that nothing else holds, so pushing into it is sound.
        unsafe { array_push(copy, &words) };
        Owned::new(vec![copy], info)
    }

    /// Checks that `path` names existing elements from this value: an index below the length of its array. Fields need no
    /// check (sema checks the labels). The value is not changed.
    pub fn check_path(&self, path: &[Step]) -> Result<(), OutOfBounds> {
        let Some((step, rest)) = path.split_first() else {
            return Ok(());
        };
        match *step {
            Step::Field(label) => self.field(label).check_path(rest),
            Step::Index(i) => {
                let len = self.array_len();
                match usize::try_from(i) {
                    Ok(index) if index < len => self.element(index).check_path(rest),
                    _ => Err(OutOfBounds { index: i, len }),
                }
            }
        }
    }

    /// This value with the part that `path` names replaced by `value`. The path is checked first (`check_path`). Each
    /// container on the path is made unique (copied when shared), and the part under it is moved out, changed, and
    /// moved back, so an unshared object is changed in place at every level.
    pub fn set_path(self, path: &[Step], value: Owned) -> Owned {
        let Some((step, rest)) = path.split_first() else {
            return value;
        };
        match *step {
            Step::Field(label) => {
                let mut record = self.make_unique();
                let (offset, field) = locate(record.info.ty(), index_of(record.info.ty(), label));
                let n = field.layout().words();
                // The part takes over the record's references to its words; the record gets them back below.
                let part = Owned::new(record.body()[offset..offset + n].to_vec(), field);
                let words = part.set_path(rest, value).into_words();
                record.put_body(offset, &words);
                record
            }
            Step::Index(i) => {
                let array = self.make_unique();
                let index = usize::try_from(i).expect("kachel-rt: set_path is given a checked index");
                let info = array.elem_info();
                let w = info.layout().words();
                // SAFETY: `array` is live and `index` is checked to be below its length.
                let all = unsafe { array_words(array.words[0]) };
                let part = Owned::new(all[index * w..(index + 1) * w].to_vec(), info);
                let words = part.set_path(rest, value).into_words();
                // SAFETY: as above; the references of the old element were moved into `part` and released with it.
                unsafe { array_set(array.words[0], index, &words) };
                array
            }
        }
    }

    /// `self` as an object nobody else holds: an array or boxed aggregate with one reference is kept, and a shared one
    /// is copied, its parts sharing their references with the original. An inline value is its own.
    fn make_unique(self) -> Owned {
        let info = self.info;
        if matches!(resolve(info.ty()), Ty::Array(_)) {
            // SAFETY: the one word of an array value is a live array object that `self` keeps alive.
            if unsafe { is_unique(self.words[0]) } {
                return self;
            }
            // SAFETY: as above; the copy takes the references its elements hold.
            let copy = unsafe { array_copy(self.words[0]) };
            drop(self);
            return Owned::new(vec![copy], info);
        }
        if !Layout::is_boxed_aggregate(info.ty(), &Installed) {
            return self;
        }
        // SAFETY: a boxed aggregate's one word is a live object that `self` keeps alive.
        if unsafe { is_unique(self.words[0]) } {
            return self;
        }
        let words = self.copy_aggregate();
        drop(self);
        Owned::new(words, info)
    }

    /// The words of a new object holding this tuple's or record's parts, each sharing its references with `self`.
    fn copy_aggregate(&self) -> Vec<u64> {
        let info = self.info;
        let parts = self.parts();
        match resolve(info.ty()) {
            Ty::Tuple(_) => build::tuple(info, parts.into_iter().map(Owned::into_words).collect()),
            _ => {
                let fields: Vec<(&str, Vec<u64>)> =
                    labels(info.ty()).into_iter().zip(parts.into_iter().map(Owned::into_words)).collect();
                build::record(info, fields)
            }
        }
    }

    /// Overwrites the words of the body of this boxed aggregate or inline value from `offset` with `words`. The caller has
    /// taken the words it replaces, so they are not released here.
    fn put_body(&mut self, offset: usize, words: &[u64]) {
        if Layout::is_boxed_aggregate(self.info.ty(), &Installed) {
            // SAFETY: a boxed aggregate's one word is a live object that `self` keeps alive, unique by `make_unique`.
            unsafe { boxed_set(self.words[0], offset, words) };
        } else {
            self.words[offset..offset + words.len()].copy_from_slice(words);
        }
    }

    /// The value of `self` at the type `ty`. A generalised value (`let nothing = []`) is one value for every type its uses
    /// give it: its empty arrays and maps are rebuilt empty with the element types of `ty`, and tuples, records and enum
    /// payloads part by part (an enum's payload types come from `install_enum_types`). Any other value keeps its words
    /// under the new type. A non-empty array or map of another element type is a bug.
    pub fn retype(self, ty: &Ty) -> Owned {
        if self.info.ty() == ty {
            return self;
        }
        let info = type_info(ty);
        match resolve(ty) {
            Ty::Array(elem) => {
                assert_eq!(
                    self.array_len(),
                    0,
                    "kachel-rt: a non-empty array of {} has another element type",
                    self.info.ty()
                );
                let mask = type_info(elem).layout().ptrs().to_vec();
                Owned::new(vec![array_new(elem.as_ref().clone(), mask, 0, Vec::new())], info)
            }
            Ty::Map(key, value) => {
                assert_eq!(self.map_len(), 0, "kachel-rt: a non-empty map of {} has another type", self.info.ty());
                let key_part = (key.as_ref().clone(), type_info(key).layout().ptrs().to_vec());
                let value_part = (value.as_ref().clone(), type_info(value).layout().ptrs().to_vec());
                Owned::new(vec![map_new(key_part, value_part, Vec::new())], info)
            }
            Ty::Tuple(_) | Ty::Record(..) => {
                let targets: Vec<Ty> = items_of(ty).into_iter().map(|(_, t)| t.clone()).collect();
                let parts: Vec<Vec<u64>> =
                    self.parts().into_iter().zip(&targets).map(|(part, t)| part.retype(t).into_words()).collect();
                let words = match resolve(ty) {
                    Ty::Tuple(_) => build::tuple(info, parts),
                    _ => build::record(info, labels(ty).into_iter().zip(parts).collect()),
                };
                Owned::new(words, info)
            }
            Ty::Enum { id, args, .. } if info.layout().ptrs().iter().any(|p| *p) => match enum_types(*id) {
                Some((params, variants)) => self.retype_variant(info, &params, &variants, args),
                None => Owned::new(self.into_words(), info),
            },
            _ => Owned::new(self.into_words(), info),
        }
    }

    /// This enum value at the enum type `info` with the arguments `args`: its payload parts take the types the arguments
    /// give their payload types in `variants` (by tag, in the parameters `params`), and the variant object is rebuilt.
    fn retype_variant(self, info: &'static TypeInfo, params: &[u32], variants: &[Vec<Ty>], args: &[Ty]) -> Owned {
        let s: Subst = params.iter().copied().zip(args.iter().cloned()).collect();
        let tag = self.tag();
        let targets: Vec<Ty> = variants[tag as usize].iter().map(|t| subst::apply(t, &s)).collect();
        let mut payload: Vec<Part> = Vec::with_capacity(targets.len());
        let mut words: Vec<u64> = Vec::new();
        for (part, target) in self.payload().into_iter().zip(&targets) {
            payload.push((target.clone(), type_info(target).layout().ptrs().to_vec()));
            words.extend(part.retype(target).into_words());
        }
        Owned::new(build::variant(info, tag, payload, &words), info)
    }

    /// The element type of an array value.
    fn elem_info(&self) -> &'static TypeInfo {
        let Ty::Array(elem) = resolve(self.info.ty()) else {
            panic!("kachel-rt: a value of {} is not an array", self.info.ty());
        };
        type_info(elem)
    }
}

/// One step of a path into a value, for `Owned::set_path`: a field by its label, or an element by its index.
#[derive(Debug, Clone, Copy)]
pub enum Step<'a> {
    Field(&'a str),
    Index(i64),
}

/// An index outside its array: the index and the length of the array (E0503 in the interpreter).
#[derive(Debug, PartialEq, Eq)]
pub struct OutOfBounds {
    pub index: i64,
    pub len: usize,
}

/// A value of `info` whose words are borrowed from another value: its pointer words gain a reference of their own
/// (`share`, for the callers outside this crate that hold words they do not own).
pub fn share_words(words: &[u64], info: &'static TypeInfo) -> Owned {
    share(words, info)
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

/// The items of a tuple or record type in layout order: the label of each record field (none for a tuple), and its type.
fn items_of(ty: &Ty) -> Vec<(Option<&str>, &Ty)> {
    match resolve(ty) {
        Ty::Tuple(items) => items.iter().map(|t| (None, t)).collect(),
        Ty::Record(fields, None) => fields.iter().map(|(l, t)| (Some(l.as_str()), t)).collect(),
        // The components of a vector are its fields `x`, `y`, `z` and `w` (ADR 0084), each a float.
        Ty::Vec(n) => COMPONENTS[..usize::from(*n)].iter().map(|c| (Some(*c), &FLOAT)).collect(),
        other => panic!("kachel-rt: a value of {other} has no items"),
    }
}

/// The labels of the components of a vector, in order.
const COMPONENTS: [&str; 4] = ["x", "y", "z", "w"];
static FLOAT: Ty = Ty::Float;

/// The word offset of item `index` in the body of a tuple or record of type `ty`, and the type of the item.
fn locate(ty: &Ty, index: usize) -> (usize, &'static TypeInfo) {
    let items = items_of(ty);
    assert!(index < items.len(), "kachel-rt: item {index} of {ty} does not exist");
    let offset = items[..index].iter().map(|(_, t)| type_info(t).layout().words()).sum();
    (offset, type_info(items[index].1))
}

/// The position of the field `label` in the record type `ty`.
fn index_of(ty: &Ty, label: &str) -> usize {
    items_of(ty)
        .iter()
        .position(|(l, _)| *l == Some(label))
        .unwrap_or_else(|| panic!("kachel-rt: the record of {ty} has no field `{label}`"))
}

/// The labels of the fields of the record type `ty`, in layout order.
fn labels(ty: &Ty) -> Vec<&str> {
    items_of(ty).into_iter().map(|(l, _)| l.expect("kachel-rt: a record field has a label")).collect()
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
