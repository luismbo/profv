//! The names and source lines of addresses of code, from the binaries that
//! ran it, as perf finds them: their symbol tables, and their debugging
//! information, which may be in a separate file found by build id.

use object::{Object, ObjectSection, ObjectSegment, ObjectSymbol, SectionFlags, SymbolKind, elf};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Reader = gimli::EndianRcSlice<gimli::RunTimeEndian>;

/// A function running at an address, or inlined there.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub name: String,
    pub file: Option<String>,
    pub line: Option<u32>,
}

/// `name` as written in its language, if it is mangled.
pub fn demangle(name: &str) -> String {
    if let Ok(demangled) = rustc_demangle::try_demangle(name) {
        return format!("{demangled:#}");
    }
    if name.starts_with("_Z")
        && let Ok(symbol) = cpp_demangle::Symbol::new(name)
        && let Ok(demangled) = symbol.demangle()
    {
        return demangled;
    }
    name.to_owned()
}

/// Functions by where they start, and where they end, if it is known, with
/// their names as mangled: demangling all of a large library takes long.
#[derive(Default)]
struct Symbols(Vec<(u64, Option<u64>, String)>);

impl Symbols {
    fn new(mut symbols: Vec<(u64, Option<u64>, String)>) -> Self {
        symbols.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        symbols.dedup_by_key(|symbol| symbol.0);
        Symbols(symbols)
    }

    fn find(&self, address: u64) -> Option<String> {
        let i = self.0.partition_point(|symbol| symbol.0 <= address).checked_sub(1)?;
        let (start, size, name) = &self.0[i];
        size.is_none_or(|size| size == 0 || address < start + size).then(|| demangle(name))
    }

    /// The function at `address`: where it starts and ends, and its name.
    /// One of unknown size ends where the next starts.
    fn range(&self, address: u64) -> Option<(u64, u64, String)> {
        let i = self.0.partition_point(|symbol| symbol.0 <= address).checked_sub(1)?;
        let (start, size, name) = &self.0[i];
        let next = self.0.get(i + 1).map_or(start + 4096, |symbol| symbol.0);
        let end = size.filter(|&size| size != 0).map_or(next, |size| start + size);
        (address < end).then(|| (*start, end, demangle(name)))
    }
}

/// An executable or library.
pub struct Image {
    /// The file offset, size and address of each part that is loaded.
    segments: Vec<(u64, u64, u64)>,
    symbols: Symbols,
    dwarf: Option<addr2line::Context<Reader>>,
    cfi: Option<Cfi>,
}

/// How to find the caller's frame from code at an address, for x86-64: the
/// canonical frame address (CFA) is the stack or frame pointer plus an
/// offset, and the return address and the caller's frame pointer were saved
/// at offsets from it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    pub cfa_from_bp: bool,
    pub cfa_offset: i64,
    /// `None` in the outermost frame.
    pub ra: Option<i64>,
    /// `None` if the frame pointer is the caller's still.
    pub bp: Option<i64>,
}

/// The call frame information of a binary: its `.eh_frame`, and the table
/// of `.eh_frame_hdr` to find what is of an address.
struct Cfi {
    eh_frame: (Vec<u8>, u64),
    hdr: Option<(Vec<u8>, u64)>,
    text: u64,
}

fn cfi_of(file: &object::File) -> Option<Cfi> {
    if file.architecture() != object::Architecture::X86_64 || !file.is_little_endian() {
        return None;
    }
    let section = |name: &str| {
        let section = file.section_by_name(name)?;
        Some((section.data().ok()?.to_vec(), section.address()))
    };
    let eh_frame = section(".eh_frame").filter(|(data, _)| !data.is_empty())?;
    let text = file.section_by_name(".text").map_or(0, |s| s.address());
    Some(Cfi { eh_frame, hdr: section(".eh_frame_hdr"), text })
}

impl Cfi {
    fn rule(&self, address: u64) -> Option<Rule> {
        use gimli::{
            BaseAddresses, CfaRule, EhFrame, EhFrameHdr, LittleEndian, RegisterRule, UnwindContext,
            UnwindSection, X86_64,
        };
        let mut bases = BaseAddresses::default().set_eh_frame(self.eh_frame.1).set_text(self.text);
        let eh_frame = EhFrame::new(&self.eh_frame.0, LittleEndian);
        let mut context = UnwindContext::new();
        let fde = match &self.hdr {
            Some((data, at)) => {
                bases = bases.set_eh_frame_hdr(*at);
                let hdr = EhFrameHdr::new(data, LittleEndian).parse(&bases, 8).ok()?;
                hdr.table()?.fde_for_address(&eh_frame, &bases, address, EhFrame::cie_from_offset)
            }
            None => eh_frame.fde_for_address(&bases, address, EhFrame::cie_from_offset),
        };
        let row =
            fde.ok()?.unwind_info_for_address(&eh_frame, &bases, &mut context, address).ok()?;
        let (cfa_from_bp, cfa_offset) = match *row.cfa() {
            CfaRule::RegisterAndOffset { register, offset } if register == X86_64::RSP => {
                (false, offset)
            }
            CfaRule::RegisterAndOffset { register, offset } if register == X86_64::RBP => {
                (true, offset)
            }
            _ => return None,
        };
        let offset = |register| match row.register(register) {
            Some(RegisterRule::Offset(offset)) => Ok(Some(offset)),
            None | Some(RegisterRule::SameValue) => Ok(None),
            Some(RegisterRule::Undefined) => Err(()),
            Some(_) => Err(()),
        };
        let ra = match row.register(X86_64::RA) {
            Some(RegisterRule::Offset(offset)) => Some(offset),
            Some(RegisterRule::Undefined) => None,
            _ => return None,
        };
        let bp = offset(X86_64::RBP).ok()?;
        Some(Rule { cfa_from_bp, cfa_offset, ra, bp })
    }
}

/// Where debuggers look for the debugging information of `build_id`.
pub(crate) fn debug_files(build_id: &[u8]) -> Vec<PathBuf> {
    let hex: String = build_id.iter().map(|byte| format!("{byte:02x}")).collect();
    if hex.len() < 3 {
        return Vec::new();
    }
    let (first, rest) = hex.split_at(2);
    let mut files = vec![PathBuf::from(format!("/usr/lib/debug/.build-id/{first}/{rest}.debug"))];
    // Where perf keeps copies, with `perf buildid-cache`.
    if let Some(home) = std::env::var_os("HOME") {
        let cache = Path::new(&home).join(".debug/.build-id").join(first).join(rest);
        files.push(cache.join("debug"));
        files.push(cache.join("elf"));
    }
    files
}

/// The contents of section `name`, uncompressed.
fn section_data(file: &object::File, name: &str) -> Option<Vec<u8>> {
    let section = file.section_by_name(name)?;
    let data = section.data().ok()?;
    let SectionFlags::Elf { sh_flags, .. } = section.flags() else { return Some(data.to_vec()) };
    if !sh_flags.contains(elf::SHF_COMPRESSED) {
        return Some(data.to_vec());
    }
    // A header, then zlib's data.
    let (kind, size, header) = if file.is_64() {
        let kind = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
        let size = u64::from_le_bytes(data.get(8..16)?.try_into().ok()?);
        (kind, size, 24)
    } else {
        let kind = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
        let size = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?);
        (kind, u64::from(size), 12)
    };
    // 1 is zlib; zstd is not read.
    if kind != 1 || !file.is_little_endian() {
        return None;
    }
    let mut out = Vec::with_capacity(size as usize);
    flate2::read::ZlibDecoder::new(data.get(header..)?).read_to_end(&mut out).ok()?;
    Some(out)
}

fn build_id_of(file: &object::File) -> Option<Vec<u8>> {
    file.build_id().ok().flatten().map(<[u8]>::to_vec)
}

fn symbols_of(file: &object::File) -> Vec<(u64, Option<u64>, String)> {
    let symbols = file.symbols().chain(file.dynamic_symbols());
    let code = symbols.filter(|s| s.kind() == SymbolKind::Text && s.address() != 0);
    let named = code.filter_map(|s| Some((s.address(), Some(s.size()), s.name().ok()?.to_owned())));
    named.filter(|symbol| !symbol.2.is_empty()).collect()
}

fn dwarf_of(file: &object::File) -> Option<addr2line::Context<Reader>> {
    file.section_by_name(".debug_info")?;
    let endian = if file.is_little_endian() {
        gimli::RunTimeEndian::Little
    } else {
        gimli::RunTimeEndian::Big
    };
    let dwarf = gimli::Dwarf::load(|id| -> Result<Reader, gimli::Error> {
        let data = section_data(file, id.name()).unwrap_or_default();
        Ok(Reader::new(Rc::from(data), endian))
    })
    .ok()?;
    addr2line::Context::from_dwarf(dwarf).ok()
}

impl Image {
    /// The binary at `path`, if it is there, and is the one that ran when it
    /// has `build_id`, or else one with its build id where debuggers look.
    pub fn load(path: &Path, build_id: Option<&[u8]>) -> Option<Image> {
        let main = std::fs::read(path).ok();
        let main = main.as_deref().and_then(|bytes| object::File::parse(bytes).ok());
        // A file that changed since is of no use.
        let main =
            main.filter(|file| build_id.is_none_or(|id| build_id_of(file).as_deref() == Some(id)));
        let build_id = build_id.map(<[u8]>::to_vec).or_else(|| main.as_ref().and_then(build_id_of));
        let others = build_id.map(|id| debug_files(&id)).unwrap_or_default();
        let others: Vec<Vec<u8>> =
            others.iter().filter_map(|path| std::fs::read(path).ok()).collect();
        let others: Vec<object::File> =
            others.iter().filter_map(|bytes| object::File::parse(&bytes[..]).ok()).collect();
        let mut files: Vec<&object::File> = main.iter().collect();
        files.extend(&others);
        if files.is_empty() {
            return None;
        }
        // Copies of a binary for debugging keep where its parts go, but not
        // their contents.
        let segments = files[0].segments().map(|s| {
            let (offset, size) = s.file_range();
            (offset, size, s.address())
        });
        let mut symbols = Vec::new();
        for file in &files {
            symbols.extend(symbols_of(file));
        }
        let dwarf = files.iter().rev().find_map(|file| dwarf_of(file));
        // Copies for debugging have no .eh_frame, or an empty one.
        let cfi = main.as_ref().and_then(cfi_of);
        Some(Image { segments: segments.collect(), symbols: Symbols::new(symbols), dwarf, cfi })
    }

    /// The address in the binary that is at `offset` in its file.
    pub fn address(&self, offset: u64) -> Option<u64> {
        let mut segments = self.segments.iter();
        let found = segments.find(|&&(start, size, _)| offset >= start && offset < start + size);
        found.map(|&(start, _, address)| address + offset - start)
    }

    /// How to find the caller of code at `address`, if the binary says.
    pub fn rule(&self, address: u64) -> Option<Rule> {
        self.cfi.as_ref()?.rule(address)
    }

    /// The function at `address`: where it starts and ends, and its name.
    pub fn function(&self, address: u64) -> Option<(u64, u64, String)> {
        self.symbols.range(address)
    }

    /// The source file and line of the code at `address`, innermost.
    pub fn line(&self, address: u64) -> Option<(Option<&str>, u32)> {
        let location = self.dwarf.as_ref()?.find_location(address).ok()??;
        Some((location.file, location.line.filter(|&line| line > 0)?))
    }

    /// The functions at `address`, innermost first, or none if it is
    /// unknown.
    pub fn places(&self, address: u64) -> Vec<Place> {
        let symbol = self.symbols.find(address);
        let mut places = Vec::new();
        if let Some(dwarf) = &self.dwarf
            && let Ok(mut frames) = dwarf.find_frames(address).skip_all_loads()
        {
            let mut found = Vec::new();
            while let Ok(Some(frame)) = frames.next() {
                let name =
                    frame.function.as_ref().and_then(|f| f.raw_name().ok()).map(|n| demangle(&n));
                let location = frame.location.as_ref();
                let file = location.and_then(|l| l.file).map(str::to_owned);
                let line = location.and_then(|l| l.line).filter(|&line| line > 0);
                found.push((name, file, line));
            }
            // The symbol names the outermost function only: an inlined one
            // without a name is left out.
            let count = found.len();
            for (i, (name, file, line)) in found.into_iter().enumerate() {
                let name = if i + 1 == count { name.or_else(|| symbol.clone()) } else { name };
                if let Some(name) = name {
                    places.push(Place { name, file, line });
                }
            }
        }
        if places.is_empty()
            && let Some(name) = symbol
        {
            let location =
                self.dwarf.as_ref().and_then(|d| d.find_location(address).ok().flatten());
            places.push(Place {
                name: name.to_owned(),
                file: location.as_ref().and_then(|l| l.file).map(str::to_owned),
                line: location.and_then(|l| l.line).filter(|&line| line > 0),
            });
        }
        places
    }
}

/// The kernel's functions, and those of its modules, from /proc/kallsyms.
pub struct Kernel {
    symbols: Vec<(u64, String, Option<String>)>,
}

impl Kernel {
    /// Those of the kernel running, if it is the one whose `_text` was at
    /// `text`, and they can be seen.
    pub fn load(text: Option<u64>) -> Option<Kernel> {
        let all = std::fs::read_to_string("/proc/kallsyms").ok()?;
        let mut symbols = Vec::new();
        let mut found_text = None;
        for line in all.lines() {
            let mut words = line.split_whitespace();
            let (Some(address), Some(kind), Some(name)) =
                (words.next(), words.next(), words.next())
            else {
                continue;
            };
            let Ok(address) = u64::from_str_radix(address, 16) else { continue };
            if name == "_text" {
                found_text = Some(address);
            }
            if address != 0 && matches!(kind, "t" | "T" | "w" | "W") {
                let module = words.next().map(|m| m.trim_matches(['[', ']']).to_owned());
                symbols.push((address, name.to_owned(), module));
            }
        }
        // Addresses are hidden from those who may not see them.
        if symbols.is_empty() || text.is_some_and(|text| found_text != Some(text)) {
            return None;
        }
        symbols.sort_by_key(|symbol| symbol.0);
        Some(Kernel { symbols })
    }

    /// The function at `address`, and its module, if it is in one.
    pub fn find(&self, address: u64) -> Option<(&str, Option<&str>)> {
        let i = self.symbols.partition_point(|symbol| symbol.0 <= address).checked_sub(1)?;
        let (_, name, module) = &self.symbols[i];
        Some((name, module.as_deref()))
    }
}

/// The functions that a JIT compiler wrote in /tmp/perf-PID.map.
pub fn perf_map(pid: u32) -> Option<impl Fn(u64) -> Option<String>> {
    let text = std::fs::read_to_string(format!("/tmp/perf-{pid}.map")).ok()?;
    let mut symbols = Vec::new();
    for line in text.lines() {
        let mut words = line.splitn(3, ' ');
        let (Some(start), Some(size), Some(name)) = (words.next(), words.next(), words.next())
        else {
            continue;
        };
        let start = u64::from_str_radix(start.trim_start_matches("0x"), 16);
        let size = u64::from_str_radix(size.trim_start_matches("0x"), 16);
        if let (Ok(start), Ok(size)) = (start, size) {
            symbols.push((start, Some(size), name.trim().to_owned()));
        }
    }
    let symbols = Symbols::new(symbols);
    Some(move |address| symbols.find(address))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(demangle("_ZN3foo3barEv"), "foo::bar()");
        assert_eq!(
            demangle("_ZN4core3ptr13drop_in_place17h0123456789abcdefE"),
            "core::ptr::drop_in_place"
        );
        assert_eq!(demangle("main"), "main");
    }

    #[inline(never)]
    fn probe() -> u64 {
        std::hint::black_box(1)
    }

    #[test]
    fn own_functions() {
        // Where this test's binary is loaded, and from where in its file.
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let exe = std::env::current_exe().unwrap();
        let address = probe as fn() -> u64 as usize as u64;
        let map = maps.lines().find_map(|line| {
            let words: Vec<_> = line.split_whitespace().collect();
            let (start, end) = words[0].split_once('-')?;
            let (start, end) =
                (u64::from_str_radix(start, 16).ok()?, u64::from_str_radix(end, 16).ok()?);
            let offset = u64::from_str_radix(words[2], 16).ok()?;
            (address >= start && address < end && words.get(5) == Some(&exe.to_str()?))
                .then_some((start, offset))
        });
        let (start, offset) = map.expect("the test is in its binary");
        let image = Image::load(&exe, None).unwrap();
        let places = image.places(image.address(address - start + offset).unwrap());
        let place = places.last().unwrap();
        assert!(place.name.ends_with("symbols::tests::probe"), "{places:?}");
        assert!(place.file.as_deref().unwrap().ends_with("symbols.rs"), "{place:?}");
        assert!(place.line.is_some());
    }
}
