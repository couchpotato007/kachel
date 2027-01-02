//! The distance between the functions of a unit (ADR 0035, point 13). Code that takes the address of a function of its own
//! unit has 32 bits for the distance. The kernel puts a mapping where it finds room, and in a process with large
//! mappings, such as the ones of a graphics driver, two mappings of one unit can be further apart than that.

use crate::Compiled;
use kachel_ir::{lower, monomorphize};
use kachel_sema::{analyze, Arg};

const GIB: usize = 1 << 30;
const PAGE: usize = 4096;

/// Takes `len` bytes of address space, at the place the kernel chooses.
fn reserve(len: usize) -> usize {
    let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE;
    // SAFETY: a new mapping at a place the kernel chooses; nothing else uses it.
    let start = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_NONE, flags, -1, 0) };
    assert_ne!(start, libc::MAP_FAILED, "the address space can be reserved");
    start as usize
}

/// Gives back address space that `reserve` took.
fn give_back(start: usize, len: usize) {
    // SAFETY: the callers pass only space that `reserve` took and that nobody uses.
    let freed = unsafe { libc::munmap(start as *mut libc::c_void, len) };
    assert_eq!(freed, 0);
}

/// Address space of which only single free pages are left, `GIB * 3` apart: the kernel fills them one by one with
/// mappings of a page, so mappings made in a row are further apart than 32 bits reach. The gaps above it, which the kernel
/// would fill first, are taken as well.
struct Holes {
    start: usize,
    len: usize,
    fill: Vec<(usize, usize)>,
}

impl Holes {
    fn new(count: usize) -> Holes {
        let len = count * 3 * GIB;
        let start = reserve(len);
        let mut fill = Vec::new();
        let mut size = GIB;
        while size >= PAGE {
            let at = reserve(size);
            if at > start {
                fill.push((at, size));
            } else {
                give_back(at, size);
                size /= 2;
            }
        }
        for i in 0..count {
            give_back(start + i * 3 * GIB + GIB, PAGE);
        }
        Holes { start, len, fill }
    }

    /// Gives the reserved space back, but not the pages in the holes, which may belong to someone by now.
    fn free(self) {
        for (at, size) in self.fill {
            give_back(at, size);
        }
        for at in (self.start..self.start + self.len).step_by(3 * GIB) {
            give_back(at, GIB);
            give_back(at + GIB + PAGE, 2 * GIB - PAGE);
        }
    }
}

#[test]
fn a_unit_links_when_the_kernel_scatters_its_mappings() {
    // Each closure takes the address of its entry; 200 of them fill many pages.
    let mut source =
        String::from("fn twice(f: fn(int) -> int, x: int): int\n  f(f(x))\nend\n\npub fn main()\n  var sum = 0\n");
    for i in 0..200 {
        source.push_str(&format!("  sum = sum + twice(fn(x) x + {i} end, 1)\n"));
    }
    source.push_str("  print(sum)\nend\n");

    let dir = std::env::temp_dir().join(format!("kachel-jit-distance-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("main.kl");
    std::fs::write(&path, source).expect("the program can be written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path }]).expect("the program can be read");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(analysis.diagnostics.is_empty(), "{:?}", analysis.diagnostics.first().map(|d| d.message.clone()));
    let program = lower(&analysis);
    let main = program.main.expect("the program has a main");
    let mono = monomorphize(&program, &[main]);

    let holes = Holes::new(64);
    let compiled = Compiled::compile(&mono);
    holes.free();
    let compiled = compiled.unwrap_or_else(|e| panic!("the JIT refuses the program: {e:?}"));
    let mut out: Vec<u8> = Vec::new();
    crate::on_program_stack(|| compiled.run_here(main, &mut out)).expect("the program does not panic");
    assert_eq!(String::from_utf8(out).expect("the output is text"), "40000\n");
}
