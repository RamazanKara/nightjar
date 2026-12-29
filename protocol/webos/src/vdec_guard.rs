//! Lets the video decoder of LG's MStar M3 TVs (webOS 4.3 and later 4.x) start H.264 as H.264.
//!
//! `MS_VDEC_Init` in the TV's `libkadaptor.so` checks the codec with `cmp r2, #0x0b; it ne;
//! cmp r2, #0x10` and so sets H.264 (0x0b) up as HEVC (0x10): the picture freezes after a few
//! seconds. Turning the first two instructions into `nop` leaves the HEVC check alone. Only the
//! copy in Nightjar's memory changes, and only where these exact bytes are.
//!
//! Ported to Rust on 2026-12-29 by RamazanKara's Rubylight (formerly Butterpollo,
//! <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only) from `modules/webos/utils/m3_kadp_fix.c`
//! of [ss4s](https://github.com/mariotaku/ss4s), commit cb02e91bb744cc28761ffa6bb4f9ad1c74a3cffd,
//! by Ningyuan Li (mariotaku), LGPL-3.0. Changed here: the symbol is also looked up in libraries
//! opened locally, the search ends with the function itself, every page of a match is unlocked
//! and gets its own protection back, and the instruction cache is flushed.

// Other systems only run the tests of the search.
#![cfg_attr(not(all(target_os = "linux", target_arch = "arm")), allow(dead_code))]

use std::fmt;
use std::ops::Range;

/// `cmp r2, #0x0b; it ne; cmp r2, #0x10` in Thumb.
const GUARD: [u8; 6] = [0x0b, 0x2a, 0x18, 0xbf, 0x10, 0x2a];
/// `nop; nop; cmp r2, #0x10`.
const OPENED: [u8; 6] = [0x00, 0xbf, 0x00, 0xbf, 0x10, 0x2a];
/// About the length of `MS_VDEC_Init`, and the most that is ever searched. [`function_end`] says
/// where this TV's really ends.
const SEARCH_BYTES: usize = 1600;

/// What became of the check, for the log.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Patched(usize),
    AlreadyPatched(usize),
    PatternAbsent,
    SymbolAbsent,
    MappingAbsent,
    /// Nothing says where the function ends, so what follows it could be changed instead.
    EndUnknown,
    MprotectFailed(String),
    /// Patched, but the step after it failed.
    Unfinished(usize, String),
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Patched(n) => write!(f, "patched {n}"),
            Self::AlreadyPatched(n) => write!(f, "already patched {n}"),
            Self::PatternAbsent => f.write_str("pattern absent"),
            Self::SymbolAbsent => f.write_str("symbol absent"),
            Self::MappingAbsent => f.write_str("mapping absent"),
            Self::EndUnknown => f.write_str("function end unknown"),
            Self::MprotectFailed(e) => write!(f, "mprotect failed: {e}"),
            Self::Unfinished(n, e) => write!(f, "patched {n}, but {e}"),
        }
    }
}

/// Where `pattern` is in `code`, which starts on an instruction. Thumb instructions are at even
/// addresses, so the same bytes at an odd offset are something else.
fn find<'a>(code: &'a [u8], pattern: &'a [u8; 6]) -> impl Iterator<Item = usize> + 'a {
    code.windows(pattern.len())
        .enumerate()
        .step_by(2)
        .filter(move |(_, window)| window == pattern)
        .map(|(at, _)| at)
}

/// From the first guard's first byte to the last guard's last.
fn guards(code: &[u8]) -> Option<Range<usize>> {
    let mut found = find(code, &GUARD);
    let first = found.next()?;
    let last = found.last().unwrap_or(first);
    Some(first..last + GUARD.len())
}

/// Opens every guard in `code` and says how many there were.
fn open_guards(code: &mut [u8]) -> usize {
    let found: Vec<usize> = find(code, &GUARD).collect();
    for &at in &found {
        code[at..at + OPENED.len()].copy_from_slice(&OPENED);
    }
    found.len()
}

/// The whole pages that hold `bytes`.
fn pages(bytes: Range<usize>, page: usize) -> Range<usize> {
    bytes.start & !(page - 1)..bytes.end.next_multiple_of(page)
}

/// Where the function at `start` ends: after its symbol's `size` (0 if the library does not say),
/// and never past `next`, the function known to follow it. That one, `MS_VDEC_GetSeqHeader`, has
/// the guard's bytes too and needs them.
fn function_end(start: usize, size: usize, next: Option<usize>) -> Option<usize> {
    let by_size = (size > 0).then(|| start.saturating_add(size));
    // The lowest bit only says that the function is Thumb code.
    let by_next = next.map(|next| next & !1).filter(|&next| next > start);
    by_size.into_iter().chain(by_next).min()
}

/// One line of `/proc/self/maps`.
#[derive(Debug, PartialEq, Eq)]
struct Mapping {
    range: Range<usize>,
    read: bool,
    write: bool,
    execute: bool,
}

impl Mapping {
    fn parse(line: &str) -> Option<Self> {
        let mut fields = line.split_ascii_whitespace();
        let (start, end) = fields.next()?.split_once('-')?;
        let [read, write, execute, ..] = fields.next()?.as_bytes() else {
            return None;
        };
        Some(Self {
            range: usize::from_str_radix(start, 16).ok()?..usize::from_str_radix(end, 16).ok()?,
            read: *read == b'r',
            write: *write == b'w',
            execute: *execute == b'x',
        })
    }

    /// The mapping `address` is in.
    fn of(maps: &str, address: usize) -> Option<Self> {
        maps.lines()
            .filter_map(Self::parse)
            .find(|mapping| mapping.range.contains(&address))
    }

    /// What may be searched of the function from `start` to `end` without leaving the mapping.
    fn search(&self, start: usize, end: usize) -> Option<Range<usize>> {
        (self.read && self.range.contains(&start)).then(|| {
            let longest = start.saturating_add(SEARCH_BYTES);
            start..end.min(longest).min(self.range.end)
        })
    }
}

/// Opens the check in this TV's decoder library, if it has it. Called once NDL has started, which
/// loads that library, and before each `NDL_DirectVideoOpen`, which calls the function. NDL may
/// have loaded the library anew since the last time, so it is looked at each time.
#[cfg(all(target_os = "linux", target_arch = "arm"))]
pub fn open(ndl: Option<&libloading::Library>) {
    let outcome = live::open(ndl);
    let machine = std::fs::read_to_string("/etc/prefs/properties/machineName").unwrap_or_default();
    let machine = match machine.trim() {
        "" => "unknown",
        name => name,
    };
    crate::logf!("ndl v1: MS_VDEC_Init codec check on {machine}: {outcome}");
}

/// No other system has the library.
#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
pub fn open(_ndl: Option<&libloading::Library>) {}

#[cfg(all(target_os = "linux", target_arch = "arm"))]
mod live {
    use std::ffi::{CStr, c_int, c_long, c_void};
    use std::io::Error;
    use std::ops::Range;

    use libloading::Library;

    use super::{Mapping, OPENED, Outcome, find, function_end, guards, open_guards, pages};

    const SYMBOL: &CStr = c"MS_VDEC_Init";
    /// Follows `MS_VDEC_Init` in the library.
    const NEXT: &CStr = c"MS_VDEC_GetSeqHeader";
    /// Asks `dladdr1` for the symbol's entry in the library (glibc's `dlfcn.h`).
    const RTLD_DL_SYMENT: c_int = 1;
    /// `__ARM_NR_cacheflush` in Linux's `asm/unistd.h`: start, end and flags, which must be 0.
    const ARM_CACHEFLUSH: c_long = 0x000f_0002;

    /// A library that something else has loaded, held so that it stays while it is patched.
    struct Loaded(*mut c_void);

    impl Loaded {
        fn find(name: &CStr) -> Option<Self> {
            // SAFETY: a C string; RTLD_NOLOAD only refers to a library that is there already.
            let handle =
                unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_NOLOAD) };
            // Not `then_some`: that would make, and so close, a null handle too.
            (!handle.is_null()).then(|| Self(handle))
        }
    }

    impl Drop for Loaded {
        fn drop(&mut self) {
            // SAFETY: the handle `dlopen` gave, closed once.
            unsafe { libc::dlclose(self.0) };
        }
    }

    fn symbol_in(handle: *mut c_void, name: &CStr) -> Option<usize> {
        // SAFETY: an open handle or RTLD_DEFAULT, and a C string.
        let symbol = unsafe { libc::dlsym(handle, name.as_ptr()) };
        (!symbol.is_null()).then_some(symbol as usize)
    }

    /// The size the library gives the function at `symbol`, 0 if it gives none.
    fn size_of(symbol: usize) -> usize {
        let mut entry: *mut c_void = std::ptr::null_mut();
        // SAFETY: plain pointers and numbers, for which zero is a value.
        let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
        // SAFETY: only looks the address up; both results are written before it returns.
        let found = unsafe {
            libc::dladdr1(
                symbol as *const c_void,
                &mut info,
                &mut entry,
                RTLD_DL_SYMENT,
            )
        };
        // An address in no function gets the one before it.
        if found == 0 || entry.is_null() || info.dli_saddr as usize & !1 != symbol & !1 {
            return 0;
        }
        // SAFETY: with RTLD_DL_SYMENT the entry is one of the loaded library's `Elf32_Sym`.
        unsafe { (*entry.cast::<libc::Elf32_Sym>()).st_size as usize }
    }

    pub fn open(ndl: Option<&Library>) -> Outcome {
        // `Library::new` opens NDL locally, so RTLD_DEFAULT does not see what came with it.
        let in_ndl = |name: &CStr| {
            // SAFETY: only the address is used, the function is not called.
            unsafe { ndl?.get::<*mut c_void>(name.to_bytes_with_nul()) }
                .ok()
                .map(|symbol| *symbol as usize)
                .filter(|&symbol| symbol != 0)
        };
        if let Some(outcome) = open_with(in_ndl) {
            return outcome;
        }
        for name in [c"libkadaptor.so.1", c"libkadaptor.so"] {
            if let Some(library) = Loaded::find(name)
                && let Some(outcome) = open_with(|name| symbol_in(library.0, name))
            {
                return outcome;
            }
        }
        open_with(|name| symbol_in(libc::RTLD_DEFAULT, name)).unwrap_or(Outcome::SymbolAbsent)
    }

    /// Opens the guards of the function where `look_up` finds it; `None` if it does not.
    fn open_with(look_up: impl Fn(&CStr) -> Option<usize>) -> Option<Outcome> {
        look_up(SYMBOL).map(|symbol| open_at(symbol, look_up(NEXT)))
    }

    /// Opens the guards of the loaded function at `symbol`, which `next` follows.
    fn open_at(symbol: usize, next: Option<usize>) -> Outcome {
        // The lowest bit only says that the function is Thumb code.
        let start = symbol & !1;
        let maps = std::fs::read("/proc/self/maps").unwrap_or_default();
        let Some(mapping) = Mapping::of(&String::from_utf8_lossy(&maps), start) else {
            return Outcome::MappingAbsent;
        };
        let Some(end) = function_end(start, size_of(symbol), next) else {
            return Outcome::EndUnknown;
        };
        let Some(search) = mapping.search(start, end) else {
            return Outcome::MappingAbsent;
        };
        // SAFETY: the range is inside one readable mapping, which a loaded library keeps.
        let code = unsafe { std::slice::from_raw_parts(start as *const u8, search.len()) };
        let Some(found) = guards(code) else {
            return match find(code, &OPENED).count() {
                0 => Outcome::PatternAbsent,
                n => Outcome::AlreadyPatched(n),
            };
        };
        let bytes = start + found.start..start + found.end;
        // SAFETY: a plain query.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        let pages = pages(bytes.clone(), page);
        let protection = [
            (mapping.read, libc::PROT_READ),
            (mapping.write, libc::PROT_WRITE),
            (mapping.execute, libc::PROT_EXEC),
        ]
        .into_iter()
        .filter_map(|(allowed, flag)| allowed.then_some(flag))
        .fold(libc::PROT_NONE, |all, flag| all | flag);
        // The pages stay executable while they are writable: other threads may be running them.
        if let Err(e) = protect(&pages, protection | libc::PROT_WRITE) {
            return Outcome::MprotectFailed(e.to_string());
        }
        // SAFETY: every page of the range was just made writable, and NDL, which calls this
        // code, has no video open.
        let code = unsafe { std::slice::from_raw_parts_mut(bytes.start as *mut u8, bytes.len()) };
        let patched = open_guards(code);
        let restored = protect(&pages, protection);
        let flushed = flush(&bytes);
        match (restored, flushed) {
            (Ok(()), Ok(())) => Outcome::Patched(patched),
            (Err(e), _) => Outcome::Unfinished(patched, format!("the pages stay writable: {e}")),
            (_, Err(e)) => Outcome::Unfinished(
                patched,
                format!("the instruction cache was not flushed: {e}"),
            ),
        }
    }

    fn protect(pages: &Range<usize>, protection: c_int) -> Result<(), Error> {
        // SAFETY: whole pages of one mapping, which keep at least the access they had.
        match unsafe { libc::mprotect(pages.start as *mut c_void, pages.len(), protection) } {
            0 => Ok(()),
            _ => Err(Error::last_os_error()),
        }
    }

    /// Makes the processor fetch the new instructions instead of the old ones it may have cached.
    fn flush(bytes: &Range<usize>) -> Result<(), Error> {
        let flags: c_long = 0;
        // SAFETY: the kernel only cleans and invalidates the caches of this mapped range.
        match unsafe { libc::syscall(ARM_CACHEFLUSH, bytes.start, bytes.end, flags) } {
            0 => Ok(()),
            _ => Err(Error::last_os_error()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::vdec_guard::GUARD;

        /// `cmp`, `it ne` and `cmp` as in the TV's function, then 1 for "goes on as HEVC", else 0.
        const RETURNS: [u8; 10] = [
            0x01, 0xd0, // beq to the 1
            0x00, 0x20, 0x70, 0x47, // movs r0, #0; bx lr
            0x01, 0x20, 0x70, 0x47, // movs r0, #1; bx lr
        ];

        fn permissions(address: usize) -> (bool, bool, bool) {
            let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
            let mapping = Mapping::of(&maps, address).unwrap();
            (mapping.read, mapping.write, mapping.execute)
        }

        /// The real calls on real code: the guard lies across two pages.
        #[test]
        fn a_guard_across_two_pages_stops_catching_h264() {
            // SAFETY: a fresh private mapping of three pages, the last given back again.
            let (base, page) = unsafe {
                let page = libc::sysconf(libc::_SC_PAGESIZE) as usize;
                let base = libc::mmap(
                    std::ptr::null_mut(),
                    3 * page,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                );
                assert_ne!(base, libc::MAP_FAILED);
                assert_eq!(libc::munmap(base.byte_add(2 * page), page), 0);
                (base as usize, page)
            };
            let start = base + page - 2;
            // SAFETY: inside the two pages above, which nothing else uses.
            unsafe {
                let code = std::slice::from_raw_parts_mut(start as *mut u8, 16);
                code[..6].copy_from_slice(&GUARD);
                code[6..].copy_from_slice(&RETURNS);
            }
            let executable = libc::PROT_READ | libc::PROT_EXEC;
            protect(&(base..base + 2 * page), executable).unwrap();
            flush(&(start..start + 16)).unwrap();
            // SAFETY: the Thumb function above, with its lowest bit set as the linker does.
            let is_hevc: extern "C" fn(c_int, c_int, c_int) -> c_int =
                unsafe { std::mem::transmute(start | 1) };
            assert_eq!((is_hevc(0, 0, 0x0b), is_hevc(0, 0, 0x10)), (1, 1));

            let end = Some(start + 16);
            assert_eq!(open_at(start | 1, None), Outcome::EndUnknown);
            assert_eq!(open_at(start | 1, end), Outcome::Patched(1));
            assert_eq!((is_hevc(0, 0, 0x0b), is_hevc(0, 0, 0x10)), (0, 1));
            for address in [base, base + page] {
                assert_eq!(permissions(address), (true, false, true));
            }
            assert_eq!(open_at(start | 1, end), Outcome::AlreadyPatched(1));
            assert_eq!(open_at(start + 8, end), Outcome::PatternAbsent);

            // SAFETY: the two pages above; the function is not called again.
            unsafe { libc::munmap(base as *mut c_void, 2 * page) };
            assert_eq!(open_at(start | 1, end), Outcome::MappingAbsent);
        }

        /// The least the TV's loader takes as a library: `MS_VDEC_Init`, whose symbol says it is
        /// `size` bytes long, and right behind it a second function with the same code, `next`.
        fn library(size: u32, next: &str) -> Vec<u8> {
            const CODE: u32 = 0x200;
            const DYNAMIC: u32 = 0x1000;
            fn words(out: &mut Vec<u8>, words: &[u32]) {
                out.extend(words.iter().flat_map(|word| word.to_le_bytes()));
            }
            let names = format!("\0{}\0{next}\0", SYMBOL.to_str().unwrap());
            let next_name = 2 + SYMBOL.count_bytes() as u32;
            // ELF, 32 bits, little-endian; a shared object for ARM, EABI 5 with soft floats.
            let mut elf = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
            words(&mut elf, &[40 << 16 | 3, 1, 0, 52, 0, 0x0500_0200]);
            words(&mut elf, &[32 << 16 | 52, 4, 0]);
            // Read and execute, read and write, the dynamic section, no executable stack.
            let code_end = CODE + 32;
            words(&mut elf, &[1, 0, 0, 0, code_end, code_end, 5, 0x1000]);
            words(&mut elf, &[1, DYNAMIC, DYNAMIC, DYNAMIC, 48, 48, 6, 0x1000]);
            words(&mut elf, &[2, DYNAMIC, DYNAMIC, DYNAMIC, 48, 48, 6, 4]);
            words(&mut elf, &[0x6474_e551, 0, 0, 0, 0, 0, 6, 4]);
            let hash = elf.len() as u32;
            words(&mut elf, &[1, 3, 1, 0, 2, 0]);
            let symbols = elf.len() as u32;
            // Global functions in section 1, Thumb.
            let function = 1 << 16 | 0x12;
            words(&mut elf, &[0; 4]);
            words(&mut elf, &[1, CODE | 1, size, function]);
            words(&mut elf, &[next_name, (CODE + 16) | 1, 16, function]);
            let strings = elf.len() as u32;
            elf.extend(names.as_bytes());
            assert!(elf.len() <= CODE as usize);
            elf.resize(CODE as usize, 0);
            for _ in 0..2 {
                elf.extend(GUARD);
                elf.extend(RETURNS);
            }
            elf.resize(DYNAMIC as usize, 0);
            words(&mut elf, &[4, hash, 5, strings, 6, symbols]);
            words(&mut elf, &[10, names.len() as u32, 11, 16, 0, 0]);
            elf
        }

        /// The function behind `MS_VDEC_Init` has the same bytes well within the 1600.
        #[test]
        fn the_function_behind_is_never_touched() {
            const OTHER: &str = "MS_VDEC_Other";
            let next = NEXT.to_str().unwrap();
            type Function = extern "C" fn(c_int, c_int, c_int) -> c_int;
            for (size, name, outcome) in [
                (16, next, Outcome::Patched(1)),
                (16, OTHER, Outcome::Patched(1)),
                (0, next, Outcome::Patched(1)),
                (1600, next, Outcome::Patched(1)),
                (0, OTHER, Outcome::EndUnknown),
            ] {
                let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                    "nightjar-vdec-{}-{size}-{name}.so",
                    std::process::id()
                ));
                std::fs::write(&path, library(size, name)).unwrap();
                // SAFETY: the library above has nothing that runs when it is loaded.
                let loaded = unsafe { Library::new(&path) };
                std::fs::remove_file(&path).unwrap();
                let loaded = loaded.unwrap();
                // SAFETY: both functions take three numbers and return one.
                let (init, behind) = unsafe {
                    (
                        *loaded.get::<Function>(SYMBOL.to_bytes_with_nul()).unwrap(),
                        *loaded.get::<Function>(name.as_bytes()).unwrap(),
                    )
                };
                let case = format!("{size} {name}");
                let start = init as usize & !1;
                assert_eq!(behind as usize & !1, start + 16, "{case}");
                assert_eq!(size_of(init as usize), size as usize, "{case}");
                assert_eq!(size_of(start + 8), 0, "{case}: not a function's start");
                assert_eq!((init(0, 0, 0x0b), behind(0, 0, 0x0b)), (1, 1), "{case}");

                assert_eq!(open(Some(&loaded)), outcome, "{case}");
                let patched = outcome == Outcome::Patched(1);
                assert_eq!(init(0, 0, 0x0b), c_int::from(!patched), "{case}");
                assert_eq!((init(0, 0, 0x10), behind(0, 0, 0x0b)), (1, 1), "{case}");
                // SAFETY: the second function's 16 bytes in the loaded library.
                let bytes = unsafe { std::slice::from_raw_parts((start + 16) as *const u8, 16) };
                assert_eq!(
                    (&bytes[..6], &bytes[6..]),
                    (&GUARD[..], &RETURNS[..]),
                    "{case}"
                );
                assert_eq!(permissions(start), (true, false, true), "{case}");
                if patched {
                    assert_eq!(open(Some(&loaded)), Outcome::AlreadyPatched(1), "{case}");
                }
            }
        }

        #[test]
        fn a_system_without_the_library_is_left_alone() {
            assert_eq!(open(None), Outcome::SymbolAbsent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `length` bytes of `movs r0, #0` with the guard at each of `at`.
    fn code(length: usize, at: &[usize]) -> Vec<u8> {
        let mut code: Vec<u8> = [0x00, 0x20].into_iter().cycle().take(length).collect();
        for &at in at {
            code[at..at + GUARD.len()].copy_from_slice(&GUARD);
        }
        code
    }

    #[test]
    fn only_the_first_two_instructions_of_each_guard_change() {
        for at in [&[][..], &[0], &[10], &[0, 6, 40], &[58]] {
            let original = code(64, at);
            let mut patched = original.clone();
            assert_eq!(open_guards(&mut patched), at.len(), "{at:?}");
            for (n, (new, old)) in patched.iter().zip(&original).enumerate() {
                let expected = match at.iter().find(|&&at| (at..at + 4).contains(&n)) {
                    Some(at) => [0x00, 0xbf, 0x00, 0xbf][n - at],
                    None => *old,
                };
                assert_eq!(*new, expected, "byte {n} of {at:?}");
            }
        }
    }

    #[test]
    fn a_second_run_changes_nothing() {
        let mut code = code(64, &[4, 20]);
        assert_eq!(open_guards(&mut code), 2);
        let once = code.clone();
        assert_eq!(guards(&code), None);
        assert_eq!(open_guards(&mut code), 0);
        assert_eq!(code, once);
        assert_eq!(find(&code, &OPENED).collect::<Vec<_>>(), [4, 20]);
    }

    #[test]
    fn a_guard_counts_only_when_all_of_it_is_in_the_search() {
        // As `MS_VDEC_GetSeqHeader`'s, right behind and across the end.
        let whole = code(SEARCH_BYTES + 32, &[SEARCH_BYTES - 6, SEARCH_BYTES + 8]);
        assert_eq!(
            guards(&whole[..SEARCH_BYTES]),
            Some(SEARCH_BYTES - 6..SEARCH_BYTES)
        );
        for inside in [2, 4] {
            let mut across = code(SEARCH_BYTES + 32, &[SEARCH_BYTES - inside]);
            let before = across.clone();
            assert_eq!(guards(&across[..SEARCH_BYTES]), None);
            assert_eq!(open_guards(&mut across[..SEARCH_BYTES]), 0);
            assert_eq!(across, before);
        }
        for short in 0..GUARD.len() {
            assert_eq!(guards(&GUARD[..short]), None);
        }
    }

    #[test]
    fn the_same_bytes_between_instructions_are_not_a_guard() {
        assert_eq!(guards(&code(64, &[7])), None);
        assert_eq!(guards(&code(64, &[7, 20, 40])), Some(20..46));
    }

    #[test]
    fn every_page_of_the_guards_is_unlocked() {
        assert_eq!(pages(0x1000..0x1006, 0x1000), 0x1000..0x2000);
        assert_eq!(pages(0x1ffa..0x2000, 0x1000), 0x1000..0x2000);
        assert_eq!(pages(0x1ffe..0x2004, 0x1000), 0x1000..0x3000);
        assert_eq!(pages(0x1100..0x2106, 0x1000), 0x1000..0x3000);
    }

    const MAPS: &str = "\
00010000-00012000 r--p 00000000 b3:16 1234       /media/developer/apps/nightjar
b6a00000-b6a40000 r-xp 00000000 b3:0a 77         /usr/lib/libkadaptor.so.1.0.0 (deleted)
b6a40000-b6a4f000 ---p 00040000 b3:0a 77         /usr/lib/libkadaptor.so.1.0.0
b6a4f000-b6a50000 rw-p 0004f000 b3:0a 77         /usr/lib/libkadaptor.so.1.0.0
not a line of the kernel's
b6b00000-b6b01000 rwxs 00000000 00:00 0
";

    #[test]
    fn the_mapping_of_an_address_keeps_its_protection() {
        let of = |address| {
            Mapping::of(MAPS, address).map(|m| (m.range.start, m.read, m.write, m.execute))
        };
        assert_eq!(of(0xb6a0_0000), Some((0xb6a0_0000, true, false, true)));
        assert_eq!(of(0xb6a3_ffff), Some((0xb6a0_0000, true, false, true)));
        assert_eq!(of(0xb6a4_0000), Some((0xb6a4_0000, false, false, false)));
        assert_eq!(of(0xb6a4_f010), Some((0xb6a4_f000, true, true, false)));
        assert_eq!(of(0xb6b0_0000), Some((0xb6b0_0000, true, true, true)));
        for outside in [0, 0xffff, 0xb6a5_0000, 0xb6b0_1000] {
            assert_eq!(of(outside), None);
        }
        assert_eq!(Mapping::of("", 0), None);
    }

    #[test]
    fn the_search_never_leaves_a_readable_mapping() {
        let search = |start| Mapping::of(MAPS, start)?.search(start, usize::MAX);
        assert_eq!(search(0xb6a0_1000), Some(0xb6a0_1000..0xb6a0_1640));
        assert_eq!(search(0xb6a3_f9c0), Some(0xb6a3_f9c0..0xb6a4_0000));
        assert_eq!(search(0xb6a3_fffe), Some(0xb6a3_fffe..0xb6a4_0000));
        assert_eq!(search(0xb6a4_0000), None, "not readable");
        // The function's own end comes first, wherever it is.
        let mapping = Mapping::of(MAPS, 0xb6a3_f000).unwrap();
        for (end, expected) in [
            (0xb6a3_f000, 0xb6a3_f000),
            (0xb6a3_f004, 0xb6a3_f004),
            (0xb6a3_f640, 0xb6a3_f640),
            (0xb6a3_f642, 0xb6a3_f640),
        ] {
            assert_eq!(
                mapping.search(0xb6a3_f000, end),
                Some(0xb6a3_f000..expected)
            );
        }
    }

    #[test]
    fn a_function_ends_at_its_size_or_the_next_one() {
        let end = |size, next| function_end(0x1000, size, next);
        assert_eq!(end(0x400, None), Some(0x1400));
        assert_eq!(end(0, Some(0x1201)), Some(0x1200), "a Thumb symbol");
        assert_eq!(end(0x400, Some(0x1201)), Some(0x1200));
        assert_eq!(end(0x400, Some(0x1801)), Some(0x1400));
        // One at or before the function does not follow it.
        for elsewhere in [0x0, 0xf01, 0x1000, 0x1001] {
            assert_eq!(end(0x400, Some(elsewhere)), Some(0x1400));
            assert_eq!(end(0, Some(elsewhere)), None);
        }
        assert_eq!(end(0, None), None);
        assert_eq!(function_end(usize::MAX - 1, 0x400, None), Some(usize::MAX));
    }

    #[test]
    fn a_guard_in_the_next_function_is_out_of_the_search() {
        let mut both = code(64, &[4, 24]);
        for (size, next) in [(20, None), (0, Some(20)), (20, Some(20)), (64, Some(20))] {
            let end = function_end(0, size, next).unwrap();
            assert_eq!(guards(&both[..end]), Some(4..10));
        }
        let before = both.clone();
        assert_eq!(open_guards(&mut both[..20]), 1);
        assert_eq!(both[20..], before[20..]);
    }

    #[test]
    fn the_log_names_each_outcome() {
        for (outcome, text) in [
            (Outcome::Patched(2), "patched 2"),
            (Outcome::AlreadyPatched(2), "already patched 2"),
            (Outcome::PatternAbsent, "pattern absent"),
            (Outcome::SymbolAbsent, "symbol absent"),
            (Outcome::MappingAbsent, "mapping absent"),
            (Outcome::EndUnknown, "function end unknown"),
            (Outcome::MprotectFailed("no".into()), "mprotect failed: no"),
        ] {
            assert_eq!(outcome.to_string(), text);
        }
    }
}
