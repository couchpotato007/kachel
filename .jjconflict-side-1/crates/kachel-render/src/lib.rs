//! Headless rendering for the shell (SPEC section 10.5, ADR 0018, ADR 0037): cosmic-text shapes and rasterizes text with the
//! bundled font, and wgpu draws the pixels (ADR 0060). Output is premultiplied RGBA8.

pub mod gpu;
pub mod paint;

mod image;

pub use gpu::Gpu;
pub use paint::{
    line_height, text_faces, text_size, text_size_pieces, Command, DrawList, Measure, Painter, Pieces, TextFace,
};

pub use cosmic_text::FontSystem;

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;

/// Why a list could not be drawn: the GPU has no usable adapter or device, the reason is the error of wgpu (E0028); or the
/// GPU cannot draw this frame (E0029): the surface is empty after scaling, larger than the device allows, or its text does
/// not fit the glyph atlas. A run-time library that cannot be loaded (the Vulkan loader) is E0030, and its text is the message.
#[derive(Debug, Clone, PartialEq)]
pub enum RenderError {
    NoAdapter(String),
    /// The message of a run-time library that cannot be loaded (E0030).
    Library(String),
    /// The frame is `width` x `height` pixels, and the device allows `max` pixels per side.
    FrameSize {
        width: u32,
        height: u32,
        max: u32,
    },
    /// The text of the frame could not be prepared or drawn: the error of glyphon.
    Text(String),
    /// The surface is `width` x `height` logical pixels at `scale`, which rounds to no pixels or to more than the address
    /// space.
    EmptyFrame {
        width: u32,
        height: u32,
        scale: f32,
    },
}

impl RenderError {
    /// The diagnostic code of the error.
    pub fn code(&self) -> &'static str {
        match self {
            RenderError::NoAdapter(_) => "E0028",
            RenderError::Library(_) => "E0030",
            RenderError::FrameSize { .. } | RenderError::Text(_) | RenderError::EmptyFrame { .. } => "E0029",
        }
    }

    /// The message after the code, without the `error[CODE]: ` prefix.
    pub fn message(&self) -> String {
        match self {
            RenderError::NoAdapter(reason) => format!("no usable GPU adapter: {reason}"),
            RenderError::Library(message) => message.clone(),
            RenderError::FrameSize { width, height, max } => {
                format!("the GPU cannot draw a frame of {width}x{height} pixels: the device allows {max} per side")
            }
            RenderError::Text(reason) => format!("the GPU cannot draw the text of the frame: {reason}"),
            RenderError::EmptyFrame { width, height, scale } => format!(
                "the surface is {width}x{height} at scale {scale}, which rounds to no pixels or to more than the address space"
            ),
        }
    }
}

thread_local! {
    /// The GPU of this thread, created on first use. A failure is kept too, so that every render reports it.
    /// `ManuallyDrop`: wgpu panics when its queue is dropped during the destruction of thread-local storage, so the GPU
    /// is never dropped there; the process end releases it.
    static GPU: RefCell<ManuallyDrop<Option<Result<Gpu, RenderError>>>> = const { RefCell::new(ManuallyDrop::new(None)) };
}

/// The software Vulkan drivers the loader finds in the devshell: lavapipe and dzn (ADR 0066). Hidden when the machine's
/// GPU cannot be told from the render nodes, so that the loader does not load them when a real GPU is there.
pub const SOFTWARE_DRIVERS: &str = "*lvp_icd*,*dzn_icd*";

/// The variables that name the Vulkan drivers or select among them. A user who sets one of them chose the drivers.
const DRIVER_VARIABLES: [&str; 5] = [
    "VK_ICD_FILENAMES",
    "VK_DRIVER_FILES",
    "VK_ADD_DRIVER_FILES",
    "VK_LOADER_DRIVERS_SELECT",
    "VK_LOADER_DRIVERS_DISABLE",
];

/// The kernel drivers of the GPUs kachel knows, with the glob of the ICD manifest names of their Vulkan drivers. The globs
/// match the ICD manifest names of Mesa (`intel_icd`, `intel_hasvk_icd`, `radeon_icd`, ...) and NVIDIA (`nvidia_icd`).
const KERNEL_DRIVERS: &[(&str, &str)] = &[
    ("i915", "*intel*"),
    ("xe", "*intel*"),
    ("amdgpu", "*radeon*"),
    ("radeon", "*radeon*"),
    ("nouveau", "*nouveau*"),
    ("nvidia", "*nvidia*"),
    ("msm", "*freedreno*"),
    ("asahi", "*asahi*"),
    ("panfrost", "*panfrost*"),
    ("panthor", "*panfrost*"),
    ("v3d", "*broadcom*"),
    ("vc4", "*broadcom*"),
    ("virtio_gpu", "*virtio*"),
];

/// What kachel does with the Vulkan loader for this process (ADR 0066).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverChoice {
    /// Load only the drivers whose ICD manifest names match these globs (`VK_LOADER_DRIVERS_SELECT`).
    Select(String),
    /// Hide the software drivers of the devshell (`VK_LOADER_DRIVERS_DISABLE`), when the GPU is unknown.
    Disable(&'static str),
}

/// The driver choice for this process, or `None` when a user variable of `DRIVER_VARIABLES` is set to a non-empty value:
/// the user chose the drivers, and kachel does not interfere. `var` reads an environment variable; `kernel_drivers` are
/// the kernel drivers of the render nodes. The globs of the known kernel drivers are selected, each once, in table order;
/// without any, the software drivers are hidden (ADR 0066).
pub fn driver_choice(var: impl Fn(&str) -> Option<String>, kernel_drivers: &[String]) -> Option<DriverChoice> {
    let user_chose = DRIVER_VARIABLES.iter().any(|name| var(name).is_some_and(|value| !value.is_empty()));
    if user_chose {
        return None;
    }
    let mut globs: Vec<&str> = Vec::new();
    for (kernel, glob) in KERNEL_DRIVERS {
        if kernel_drivers.iter().any(|driver| driver == kernel) && !globs.contains(glob) {
            globs.push(glob);
        }
    }
    if globs.is_empty() {
        Some(DriverChoice::Disable(SOFTWARE_DRIVERS))
    } else {
        Some(DriverChoice::Select(globs.join(",")))
    }
}

/// The kernel drivers of the render nodes (`/sys/class/drm/renderD*/device/driver`), sorted. Entries that cannot be read
/// are skipped.
fn render_node_drivers() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut drivers: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("renderD"))
        .filter_map(|entry| std::fs::read_link(entry.path().join("device/driver")).ok())
        .filter_map(|link| link.file_name().map(|name| name.to_string_lossy().into_owned()))
        .collect();
    drivers.sort();
    drivers
}

/// The driver choice made by `choose_vulkan_drivers`, or unset when none was made (no user variable applies, or no call).
static CHOICE: OnceLock<DriverChoice> = OnceLock::new();

/// Sets the Vulkan loader variables for this process so that it loads only the drivers of the machine's GPU, selected by
/// the kernel drivers of the render nodes; when none is known, it hides the software drivers (ADR 0066). Nothing is set
/// when a user variable names the drivers. The environment is process-wide, so this must be called before any other
/// thread starts. Measured on niri (Intel Iris Xe, kernel driver i915): `VK_LOADER_DRIVERS_SELECT='*intel*'` leaves out
/// LLVM, which hiding lavapipe and dzn did not.
pub fn choose_vulkan_drivers() {
    let Some(choice) = driver_choice(|name| std::env::var(name).ok(), &render_node_drivers()) else {
        return;
    };
    match &choice {
        DriverChoice::Select(globs) => std::env::set_var("VK_LOADER_DRIVERS_SELECT", globs),
        DriverChoice::Disable(globs) => std::env::set_var("VK_LOADER_DRIVERS_DISABLE", globs),
    }
    let _ = CHOICE.set(choice);
}

/// The driver choice that `choose_vulkan_drivers` made for this process, if it made one.
pub(crate) fn chosen_drivers() -> Option<&'static DriverChoice> {
    CHOICE.get()
}

/// Draws `list` on the GPU (ADR 0037). Without a usable adapter it is E0028; without the Vulkan loader E0030.
pub fn render(list: &DrawList, fs: &mut FontSystem) -> Result<Frame, RenderError> {
    with_gpu(Gpu::new, |gpu| gpu.render(list, fs))
}

/// Runs `f` on the GPU of this thread, the one process GPU (ADR 0063). `create` makes it on the first use; if that fails,
/// every use reports the same error (E0028, or E0030 for a library that cannot be loaded).
pub fn with_gpu<R>(
    create: impl FnOnce() -> Result<Gpu, RenderError>,
    f: impl FnOnce(&mut Gpu) -> Result<R, RenderError>,
) -> Result<R, RenderError> {
    GPU.with(|slot| {
        let mut slot = slot.borrow_mut();
        match (*slot).get_or_insert_with(create) {
            Ok(gpu) => f(gpu),
            Err(error) => Err(error.clone()),
        }
    })
}

/// The largest side of a texture the device of this thread allows, once its GPU exists (M7-12); None before that.
pub fn texture_limit() -> Option<u32> {
    GPU.with(|slot| match slot.borrow().as_ref() {
        Some(Ok(gpu)) => Some(gpu.texture_limit()),
        _ => None,
    })
}

/// Frees the layer textures of the GPU of this thread that are gone (ADR 0078, M7-05). It makes no GPU: a thread
/// that has drawn nothing has no textures to free.
pub fn free_layers() {
    GPU.with(|slot| {
        if let Some(Ok(gpu)) = slot.borrow_mut().as_mut() {
            gpu.free_layers();
        }
    });
}

/// The bundled faces (DejaVu Sans regular and bold, see `fonts/LICENSE`). They are the only fonts the renderer loads.
pub const FONT_DATA: &[u8] = include_bytes!("../fonts/DejaVuSans.ttf");
/// The bold face of the bundled family (weight 700, ADR 0033).
pub const FONT_DATA_BOLD: &[u8] = include_bytes!("../fonts/DejaVuSans-Bold.ttf");
/// The family name of the bundled face, as stored in the font.
pub const FONT_FAMILY: &str = "DejaVu Sans";

/// The character coverage of the bundled faces: the regular one, and the bold one when `bold` (M7-14). Read once.
pub fn bundled_coverage(bold: bool) -> std::sync::Arc<kachel_font::coverage::Coverage> {
    static FACES: OnceLock<[std::sync::Arc<kachel_font::coverage::Coverage>; 2]> = OnceLock::new();
    let faces = FACES.get_or_init(|| {
        let regular = kachel_font::coverage::of_bytes(FONT_DATA, 0).unwrap_or_default();
        let bold = kachel_font::coverage::of_bytes(FONT_DATA_BOLD, 0).unwrap_or_default();
        [std::sync::Arc::new(regular), std::sync::Arc::new(bold)]
    });
    faces[usize::from(bold)].clone()
}

/// A rendered surface: `width` x `height` device pixels, premultiplied RGBA8, row-major, without padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Frame {
    /// The frame as PNG bytes: RGBA8, straight alpha (the pixels are demultiplied, see `demultiply`), no interlacing.
    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        let (width, height) = (self.width, self.height);
        if width == 0 || height == 0 {
            return Err("an empty frame".to_string());
        }
        if self.pixels.len() != width as usize * height as usize * 4 {
            return Err("a frame of the wrong size".to_string());
        }
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::default());
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&demultiply(&self.pixels)).map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
        Ok(out)
    }
}

/// Premultiplied RGBA8 to straight RGBA8: each colour channel `c` becomes `c * 255 / a`, rounded to the nearest value; a
/// pixel with alpha 0 becomes all zero.
fn demultiply(pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len());
    for px in pixels.as_chunks::<4>().0 {
        let a = px[3] as u32;
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        for &c in &px[..3] {
            // Round half up: (2 * c * 255 + a) / (2 * a) is c * 255 / a rounded to the nearest integer.
            // A colour above its alpha (not a valid premultiplied pixel) stops at 255 instead of wrapping.
            out.push(((2 * c as u32 * 255 + a) / (2 * a)).min(255) as u8);
        }
        out.push(px[3]);
    }
    out
}

/// The part of `frame` at (`x`, `y`) with the size `w` x `h`, in pixels, cut to the frame. None if it is empty or not
/// inside the frame.
pub fn crop(frame: &Frame, x: u32, y: u32, w: u32, h: u32) -> Option<Frame> {
    i32::try_from(x).ok()?;
    i32::try_from(y).ok()?;
    let right = x.checked_add(w)?.min(frame.width);
    let bottom = y.checked_add(h)?.min(frame.height);
    if right <= x || bottom <= y {
        return None;
    }
    let (width, height) = (right - x, bottom - y);
    let row = width as usize * 4;
    let stride = frame.width as usize * 4;
    let mut pixels = Vec::with_capacity(row * height as usize);
    for line in y..bottom {
        let start = line as usize * stride + x as usize * 4;
        pixels.extend_from_slice(&frame.pixels[start..start + row]);
    }
    Some(Frame { width, height, pixels })
}

/// A font system whose database holds exactly the two bundled faces. System fonts are never read.
pub fn font_system() -> FontSystem {
    let mut db = fontdb::Database::new();
    db.load_font_data(FONT_DATA.to_vec());
    db.load_font_data(FONT_DATA_BOLD.to_vec());
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}

/// The start of the family name that a face of a project file has in the database.
const FILE_FAMILY: &str = "kachel-file:";

/// The face of `face` in the database of `fs`, for a text to draw in: the file is read once, when a text first uses it.
/// `None` when the file cannot be read, and the text is then drawn in the bundled font.
///
/// The face is in the database under a family name of its own, made from its file, and as an upright face of normal
/// width: so a text gets exactly this file, also when its family is named like the bundled one or has only an italic
/// face. A project face is read into memory, so the file may change later. A system face (`mapped`) is loaded by its
/// path with `load_font_file`, which keeps the file as the source of the face and maps it: a package replaces a system
/// font by a rename, which leaves the mapping intact. The database clears the match cache of the font system
/// (cosmic-text `db_mut`), so a match made before a load is not kept.
pub fn typeface(fs: &mut FontSystem, face: Option<&kachel_font::Face>, weight: u16) -> Option<TextFace> {
    let face = face?;
    let family = format!("{FILE_FAMILY}{}#{}", face.path.display(), face.index);
    let loaded = fs.db().faces().find(|info| info.families.iter().any(|(name, _)| *name == family)).map(|info| info.id);
    let id = match loaded {
        Some(id) => id,
        None => {
            // A system face is mapped (its file is not a memory of this process); a project face is read.
            let mut file = fontdb::Database::new();
            if face.mapped {
                file.load_font_file(&face.path).ok()?;
            } else {
                let bytes = std::fs::read(&face.path).ok()?;
                file.load_font_data(bytes);
            }
            let mut info = file.faces().find(|info| info.index == face.index)?.clone();
            info.families = vec![(family.clone(), fontdb::Language::English_UnitedStates)];
            info.style = fontdb::Style::Normal;
            info.stretch = fontdb::Stretch::Normal;
            info.weight = fontdb::Weight(face.weight);
            fs.db_mut().push_face_info(info)
        }
    };
    // A variable font draws the weight that the text asks for, a static one its own.
    Some(TextFace { family, weight: face.weight_for(weight), id })
}

/// Forgets the faces of project files that changed or are gone: a new generation of the program reads them again (M7-13).
/// Such a face gets a new id, so the texts that were shaped in the old one are not used again. An unchanged face and a
/// system face (mapped) keep their id: the font system never drops the font of an id it has drawn with, so a new id per
/// reload would keep the file in memory once more each time (ADR 0110, "Reloads (#282)").
pub fn forget_typefaces(fs: &mut FontSystem) {
    let changed = |info: &fontdb::FaceInfo| {
        let file = info.families.iter().find_map(|(name, _)| name.strip_prefix(FILE_FAMILY));
        let (Some(file), fontdb::Source::Binary(read)) = (file, &info.source) else { return false };
        let path = file.rsplit_once('#').map_or(file, |(path, _)| path);
        !std::fs::read(path).is_ok_and(|now| now == (**read).as_ref())
    };
    let files: Vec<fontdb::ID> = fs.db().faces().filter(|info| changed(info)).map(|info| info.id).collect();
    for id in files {
        fs.db_mut().remove_face(id);
    }
}

/// A pixel where two renders differ: its position (x, y) and its straight RGBA on each side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixelDifference {
    pub x: u32,
    pub y: u32,
    pub interp: [u8; 4],
    pub jit: [u8; 4],
}

/// Decodes a PNG of RGBA8 pixels: the width, the height and the straight RGBA bytes. None for any other file.
fn decode_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some((info.width, info.height, buf))
}

/// The first pixel where two PNG files of a render differ (`--backend=both`, ADR 0040). `None` when the pixels are the
/// same, or when a file does not decode (the caller then compares the bytes).
pub fn first_pixel_difference(a: &[u8], b: &[u8]) -> Option<PixelDifference> {
    let ((aw, ah, a), (bw, bh, b)) = (decode_rgba(a)?, decode_rgba(b)?);
    if (aw, ah) != (bw, bh) {
        return None;
    }
    let width = aw as usize;
    let index = a.chunks(4).zip(b.chunks(4)).position(|(x, y)| x != y)?;
    let pixel = |data: &[u8]| -> [u8; 4] { data[index * 4..index * 4 + 4].try_into().expect("four bytes of a pixel") };
    Some(PixelDifference { x: (index % width) as u32, y: (index / width) as u32, interp: pixel(&a), jit: pixel(&b) })
}

/// Points wgpu at lavapipe for the in-process GPU tests of this crate: once per test process, from `KACHEL_LAVAPIPE_ICD`
/// (set by the devshell), before the first render. It panics when the variable is missing.
#[cfg(test)]
pub(crate) fn use_lavapipe() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let icd = std::env::var("KACHEL_LAVAPIPE_ICD")
            .expect("KACHEL_LAVAPIPE_ICD is not set: run the tests with `nix develop -c cargo test`");
        std::env::set_var("VK_ICD_FILENAMES", icd);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A colour larger than its alpha (a premultiplied pixel that is brighter than it is opaque) is at most 255 when
    /// demultiplied: the quotient was truncated to 8 bits, and 510 wrapped to 254.
    #[test]
    fn a_colour_above_its_alpha_demultiplies_to_255_and_does_not_wrap() {
        assert_eq!(demultiply(&[200, 200, 200, 100]), vec![255, 255, 255, 100]);
    }

    /// A thread that rendered on the GPU ends without a panic: its GPU is dropped while the thread-local storage is being
    /// destroyed, which wgpu does not allow (the golden run of M4-10 panicked there). With lavapipe the render must work.
    #[test]
    fn a_thread_that_rendered_on_the_gpu_ends_without_a_panic() {
        use_lavapipe();
        let handle = std::thread::spawn(move || {
            let mut fs = font_system();
            let mut painter = Painter::new(&mut fs, 8, 8, 1.0, [0, 0, 0, 255]).expect("a surface");
            painter.rect(0.0, 0.0, 4.0, 4.0, 0.0, [255, 0, 0, 255]);
            render(&painter.finish(), &mut fs).expect("the GPU renders with lavapipe");
        });
        handle.join().expect("the thread ends without a panic");
    }

    /// The bundled faces are the only fonts of the database: the regular and the bold face of DejaVu Sans (M4-06).
    #[test]
    fn font_database_holds_only_the_bundled_faces() {
        let mut fs = font_system();
        let faces: Vec<_> = fs.db_mut().faces().collect();
        assert_eq!(faces.len(), 2, "expected exactly the two bundled faces, found {}", faces.len());
        let mut weights: Vec<u16> = faces.iter().map(|face| face.weight.0).collect();
        weights.sort_unstable();
        assert_eq!(weights, vec![400, 700], "the regular and the bold face");
        for face in &faces {
            assert!(
                face.families.iter().any(|(name, _)| name == FONT_FAMILY),
                "bundled face is not {FONT_FAMILY}: {:?}",
                face.families
            );
        }
    }

    /// A 4x3 frame whose pixel (x, y) has the red channel `x` and the green channel `y`.
    fn grid() -> Frame {
        let mut pixels = Vec::new();
        for y in 0..3u8 {
            for x in 0..4u8 {
                pixels.extend_from_slice(&[x, y, 0, 255]);
            }
        }
        Frame { width: 4, height: 3, pixels }
    }

    #[test]
    fn crop_takes_the_rectangle_and_cuts_it_to_the_frame() {
        let inner = crop(&grid(), 1, 1, 2, 1).expect("a crop inside the frame");
        assert_eq!((inner.width, inner.height), (2, 1));
        assert_eq!(inner.pixels, [1, 1, 0, 255, 2, 1, 0, 255]);
        let cut = crop(&grid(), 3, 2, 5, 5).expect("a crop that leaves the frame");
        assert_eq!((cut.width, cut.height), (1, 1));
        assert_eq!(cut.pixels, [3, 2, 0, 255]);
    }

    #[test]
    fn crop_is_none_outside_the_frame_or_when_empty() {
        assert_eq!(crop(&grid(), 4, 0, 1, 1), None);
        assert_eq!(crop(&grid(), 0, 0, 0, 2), None);
    }

    /// A frame is written as straight RGBA: each channel is demultiplied, rounded to the nearest value, and an alpha of 0
    /// is all zero. The decoded PNG holds exactly those bytes.
    #[test]
    fn a_frame_round_trips_through_png_with_demultiplied_pixels() {
        let frame = Frame { width: 3, height: 1, pixels: vec![128, 0, 0, 128, 10, 0, 0, 20, 0, 0, 0, 0] };
        let png = frame.encode_png().expect("a PNG");
        let (width, height, rgba) = decode_rgba(&png).expect("the PNG decodes as RGBA8");
        assert_eq!((width, height), (3, 1));
        // 128 * 255 / 128 = 255; 10 * 255 / 20 = 127.5, rounded up to 128.
        assert_eq!(rgba, [255, 0, 0, 128, 128, 0, 0, 20, 0, 0, 0, 0]);
    }

    #[test]
    fn an_empty_frame_or_one_of_the_wrong_size_has_no_png() {
        assert!(Frame { width: 0, height: 1, pixels: vec![] }.encode_png().is_err());
        assert!(Frame { width: 2, height: 1, pixels: vec![0; 4] }.encode_png().is_err());
    }

    /// A 3x2 frame filled with one colour, and the same with the red of the pixel (2, 1) changed.
    fn pngs() -> (Vec<u8>, Vec<u8>) {
        let a = Frame { width: 3, height: 2, pixels: [10, 20, 30, 255].repeat(6) };
        let mut b = a.clone();
        b.pixels[(3 + 2) * 4] = 99;
        (a.encode_png().expect("a PNG"), b.encode_png().expect("a PNG"))
    }

    #[test]
    fn first_pixel_difference_names_the_pixel_that_differs() {
        let (a, b) = pngs();
        assert_eq!(
            first_pixel_difference(&a, &b),
            Some(PixelDifference { x: 2, y: 1, interp: [10, 20, 30, 255], jit: [99, 20, 30, 255] })
        );
    }

    #[test]
    fn first_pixel_difference_is_none_for_equal_pixels_and_for_files_that_do_not_decode() {
        let (a, _) = pngs();
        assert_eq!(first_pixel_difference(&a, &a), None, "the same pixels");
        assert_eq!(first_pixel_difference(&a, b"not a png"), None, "a file that does not decode");
    }

    /// The choice for the variables in `set` (name, value) and the kernel drivers `kernel`.
    fn choice_with(set: &[(&str, &str)], kernel: &[&str]) -> Option<DriverChoice> {
        let kernel: Vec<String> = kernel.iter().map(|s| s.to_string()).collect();
        driver_choice(|name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()), &kernel)
    }

    fn select(globs: &str) -> Option<DriverChoice> {
        Some(DriverChoice::Select(globs.to_string()))
    }

    #[test]
    fn a_user_driver_variable_leaves_the_drivers_alone() {
        for name in DRIVER_VARIABLES {
            assert_eq!(choice_with(&[(name, "/some/value")], &["i915"]), None, "{name} is set by the user");
        }
    }

    #[test]
    fn an_empty_driver_variable_counts_as_unset() {
        for name in DRIVER_VARIABLES {
            assert_eq!(choice_with(&[(name, "")], &["i915"]), select("*intel*"), "{name} is empty");
        }
    }

    #[test]
    fn the_drivers_of_the_render_node_are_selected() {
        assert_eq!(choice_with(&[], &["i915"]), select("*intel*"));
        assert_eq!(choice_with(&[], &["i915", "amdgpu"]), select("*intel*,*radeon*"));
        assert_eq!(choice_with(&[], &["xe", "i915"]), select("*intel*"), "one glob per driver name");
    }

    #[test]
    fn an_unknown_kernel_driver_falls_back_to_hiding_the_software_drivers() {
        assert_eq!(choice_with(&[], &[]), Some(DriverChoice::Disable(SOFTWARE_DRIVERS)));
        assert_eq!(choice_with(&[], &["vkms"]), Some(DriverChoice::Disable(SOFTWARE_DRIVERS)));
    }
}
