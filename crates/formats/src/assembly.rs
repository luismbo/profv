//! The machine code of a function, with its samples, from the binary that
//! ran it: what the Firefox Profiler and `perf annotate` show.

use crate::symbols::{Image, debug_files};
use iced_x86::{
    Decoder, DecoderOptions, Formatter, Instruction, IntelFormatter, SymbolResolver, SymbolResult,
};
use model::source::{Annotation, Weights, annotate};
use model::state::State;
use model::{FuncId, Library};
use object::{Architecture, Object, ObjectSegment};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// A line of a listing: an instruction, or the name of the function that
/// those after it are of.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// `None` for names, and for the samples of addresses of no function.
    pub address: Option<u64>,
    pub text: String,
    /// The line of source it was made from, and its file if it is not the
    /// function's.
    pub source: Option<String>,
    pub weights: Weights,
}

/// The code of a function, with its samples.
#[derive(Debug)]
pub struct Listing {
    pub func: FuncId,
    /// The binary, if it was found and read.
    pub path: Option<PathBuf>,
    /// Why there's no code, if there isn't.
    pub problem: Option<String>,
    pub rows: Vec<Row>,
    pub annotation: Annotation,
}

fn hex(text: &str) -> Option<Vec<u8>> {
    let pairs = text.as_bytes().chunks(2);
    pairs.map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()).collect()
}

/// The binary of `library`, with its contents: where it was, or else by its
/// name in one of `roots`, or else in perf's cache of binaries.
fn binary(library: &Library, roots: &[PathBuf]) -> Option<(PathBuf, Vec<u8>)> {
    let path = Path::new(&library.path);
    let id = library.build_id.as_deref().and_then(hex);
    let mut places = vec![path.to_path_buf()];
    if let Some(name) = path.file_name() {
        places.extend(roots.iter().map(|root| root.join(name)));
    }
    if let Some(id) = &id {
        places.extend(debug_files(id).into_iter().filter(|p| p.ends_with("elf")));
    }
    places.into_iter().find_map(|place| {
        let bytes = std::fs::read(&place).ok()?;
        let file = object::File::parse(&bytes[..]).ok()?;
        let same = id.as_ref().is_none_or(|id| file.build_id().ok().flatten() == Some(&id[..]));
        drop(file);
        same.then_some((place, bytes))
    })
}

/// Names of functions that code jumps to, for the formatter.
struct Names(HashMap<u64, String>);

impl SymbolResolver for Names {
    fn symbol(
        &mut self,
        _instruction: &Instruction,
        _operand: u32,
        _instruction_operand: Option<u32>,
        address: u64,
        _address_size: u32,
    ) -> Option<SymbolResult<'_>> {
        self.0.get(&address).map(|name| SymbolResult::with_str(address, name))
    }
}

/// The instructions from `start` to `end`, with their addresses.
fn decode(bitness: u32, code: &[u8], start: u64) -> Vec<Instruction> {
    let mut decoder = Decoder::with_ip(bitness, code, start, DecoderOptions::NONE);
    let mut instructions = Vec::new();
    while decoder.can_decode() {
        instructions.push(decoder.decode());
    }
    instructions
}

/// The bytes of the code from `start` to `end`.
fn code<'a>(file: &object::File<'a>, start: u64, end: u64) -> Option<&'a [u8]> {
    file.segments().find_map(|segment| {
        let base = segment.address();
        let data = segment.data().ok()?;
        let from = usize::try_from(start.checked_sub(base)?).ok()?;
        let to = usize::try_from(end - base).ok()?;
        data.get(from..to.min(data.len()))
    })
}

impl Listing {
    /// Where `func` spent the samples that `state` shows, in the code of its
    /// binary as `binary` finds it.
    pub fn new(state: &State, func: FuncId, roots: &[PathBuf]) -> Self {
        let annotation = annotate(state, func);
        let mut listing = Listing { func, path: None, problem: None, rows: Vec::new(), annotation };
        if let Err(problem) = listing.disassemble(state, roots) {
            listing.problem = Some(problem);
            listing.rows.clear();
        }
        listing
    }

    fn disassemble(&mut self, state: &State, roots: &[PathBuf]) -> Result<(), String> {
        let profile = &state.profile;
        let func = &profile.funcs[self.func as usize];
        let library = func.library.and_then(|l| profile.libraries.get(l as usize));
        let library = library.ok_or("Its binary is unknown")?;
        if self.annotation.addresses.is_empty() {
            return Err("The profile has no addresses of its code".into());
        }
        let name = || Path::new(&library.path).display().to_string();
        let (path, bytes) =
            binary(library, roots).ok_or_else(|| format!("Can't find {}", name()))?;
        let file =
            object::File::parse(&bytes[..]).map_err(|e| format!("Can't read {}: {e}", name()))?;
        let bitness = match file.architecture() {
            Architecture::X86_64 => 64,
            Architecture::X86_64_X32 | Architecture::I386 => 32,
            other => return Err(format!("Only x86 code can be disassembled, not {other:?}")),
        };
        let image = Image::load(&path, library.build_id.as_deref().and_then(hex).as_deref())
            .ok_or_else(|| format!("Can't read {}", name()))?;
        // The binary's own addresses of the samples.
        let mut sampled: BTreeMap<u64, Weights> = BTreeMap::new();
        let mut outside = Weights::default();
        for (&address, weights) in &self.annotation.addresses {
            let own = match library.loaded {
                Some((start, offset)) => {
                    address.checked_sub(start).and_then(|a| image.address(a + offset))
                }
                None => Some(address),
            };
            match own {
                Some(own) => {
                    let w = sampled.entry(own).or_default();
                    w.own += weights.own;
                    w.total += weights.total;
                }
                None => {
                    outside.own += weights.own;
                    outside.total += weights.total;
                }
            }
        }
        // The functions that the samples are in, in order.
        let mut functions: BTreeMap<u64, (u64, String)> = BTreeMap::new();
        for &address in sampled.keys() {
            match image.function(address) {
                Some((start, end, name)) => {
                    functions.entry(start).or_insert_with(|| (end, name.to_owned()));
                }
                None => {
                    let w = sampled[&address];
                    outside.own += w.own;
                    outside.total += w.total;
                }
            }
        }
        if outside.total != 0.0 || outside.own != 0.0 {
            let text = "(outside known functions)".to_owned();
            self.rows.push(Row { address: None, text, source: None, weights: outside });
        }
        let own_file = func.file.as_deref();
        for (start, (end, name)) in functions {
            let code = code(&file, start, end).ok_or_else(|| format!("{name} has no code"))?;
            let instructions = decode(bitness, code, start);
            // Calls and jumps to other functions show their names.
            let mut names = HashMap::new();
            for instruction in &instructions {
                let target = instruction.near_branch_target();
                if target != 0
                    && !(start..end).contains(&target)
                    && let Some((at, _, callee)) = image.function(target)
                {
                    let callee = if at == target {
                        callee.to_owned()
                    } else {
                        format!("{callee}+{:#x}", target - at)
                    };
                    names.insert(target, callee);
                }
            }
            let mut formatter = IntelFormatter::with_options(Some(Box::new(Names(names))), None);
            formatter.options_mut().set_space_after_operand_separator(true);
            formatter.options_mut().set_hex_prefix("0x");
            formatter.options_mut().set_hex_suffix("");
            formatter.options_mut().set_uppercase_hex(false);
            formatter.options_mut().set_branch_leading_zeros(false);
            formatter.options_mut().set_show_branch_size(false);
            self.rows.push(Row {
                address: None,
                text: format!("{name}:"),
                source: None,
                weights: Weights::default(),
            });
            for instruction in instructions {
                let mut text = String::new();
                formatter.format(&instruction, &mut text);
                let (ip, after) = (instruction.ip(), instruction.next_ip());
                // Callers' addresses are of the last byte of their calls.
                let mut weights = Weights::default();
                for (_, w) in sampled.range(ip..after) {
                    weights.own += w.own;
                    weights.total += w.total;
                }
                let source = image.line(ip).map(|(file, line)| match file {
                    Some(file) if Some(file) != own_file => {
                        let base = file.rsplit('/').next().unwrap_or(file);
                        format!("{base}:{line}")
                    }
                    _ => line.to_string(),
                });
                self.rows.push(Row { address: Some(ip), text, source, weights });
            }
        }
        self.path = Some(path);
        Ok(())
    }

    /// The row of the instruction with the most samples, running or
    /// calling.
    pub fn hottest(&self) -> Option<usize> {
        let known = self.rows.iter().enumerate().filter(|(_, row)| row.address.is_some());
        let busy = known.filter(|(_, row)| row.weights.total != 0.0);
        let key = |row: &Row| (row.weights.total.abs(), row.weights.own.abs());
        busy.max_by(|a, b| key(a.1).partial_cmp(&key(b.1)).unwrap().then(b.0.cmp(&a.0)))
            .map(|(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::state::Selection;
    use model::view::ViewOptions;
    use model::{Frame, Func, Profile, Thread};

    #[inline(never)]
    fn probe() -> u64 {
        std::hint::black_box(7)
    }

    /// Where this test's binary is in memory: where the part with `address`
    /// starts, and its offset in the file.
    fn own_map(address: u64) -> (u64, u64) {
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let found = maps.lines().find_map(|line| {
            let words: Vec<_> = line.split_whitespace().collect();
            let (start, end) = words[0].split_once('-')?;
            let (start, end) =
                (u64::from_str_radix(start, 16).ok()?, u64::from_str_radix(end, 16).ok()?);
            let offset = u64::from_str_radix(words[2], 16).ok()?;
            (address >= start && address < end && words.get(5) == Some(&exe.as_str()))
                .then_some((start, offset))
        });
        found.expect("the test is in its binary")
    }

    /// A profile of one sample in `probe`, in `library`.
    fn state(library: Option<Library>) -> State {
        let address = probe as fn() -> u64 as usize as u64;
        let mut p = Profile::default();
        p.funcs.push(Func {
            name: "probe".into(),
            library: library.as_ref().map(|_| 0),
            ..Func::default()
        });
        p.libraries.extend(library);
        p.frames.push(Frame { func: 0, line: None, address: Some(address) });
        let mut thread = Thread::default();
        thread.stacks.push(p.stacks.intern_path([0]));
        p.threads.push(thread);
        let selection = Selection::all(&p);
        State::new(p, selection, ViewOptions::default())
    }

    #[test]
    fn code() {
        let address = probe as fn() -> u64 as usize as u64;
        let exe = std::env::current_exe().unwrap();
        let library = Library {
            path: exe.to_string_lossy().into_owned(),
            build_id: None,
            loaded: Some(own_map(address)),
        };
        let listing = Listing::new(&state(Some(library)), 0, &[]);
        assert_eq!(listing.problem, None);
        assert_eq!(listing.path.as_ref(), Some(&exe));
        assert!(listing.rows[0].text.contains("probe"), "{:?}", listing.rows[0]);
        let busy: Vec<&Row> = listing.rows.iter().filter(|r| r.weights.own != 0.0).collect();
        assert_eq!(busy.len(), 1);
        assert_eq!(busy[0].weights, Weights { own: 1.0, total: 1.0 });
        assert_eq!(listing.hottest().map(|i| &listing.rows[i]), Some(busy[0]));
        // The rest of the function is there too.
        assert!(listing.rows.iter().any(|row| row.text.starts_with("ret")));
    }

    #[test]
    fn problems() {
        let problem = |library| Listing::new(&state(library), 0, &[]).problem.unwrap();
        assert_eq!(problem(None), "Its binary is unknown");
        let library = Library { path: "/nowhere/probe".into(), ..Library::default() };
        assert_eq!(problem(Some(library)), "Can't find /nowhere/probe");
    }
}
