//! perf.data, the files that Linux's `perf record` writes, whose addresses are
//! named here from the binaries that ran, as `perf report` does.
//!
//! A file has a header, the attributes of each event recorded, the records,
//! and sections of features, such as the names of events and the build ids
//! of binaries. Records say which threads there are, where binaries were
//! loaded in each process, and samples, with their call chains. `perf record
//! -o -` writes records only, the attributes and features among them.
//!
//! As with `perf script`, every sample counts as one.

use crate::Options;
use crate::builder::Builder;
use crate::perf::event_name;
use crate::symbols::{Image, Kernel, Place, Rule, perf_map};
use anyhow::{Context, Result, bail};
use model::{Frame, Func, Kind, Library, Mode, Profile, Thread};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const MAGIC: &[u8; 8] = b"PERFILE2";

// Kinds of records.
const MMAP: u32 = 1;
const LOST: u32 = 2;
const COMM: u32 = 3;
const FORK: u32 = 7;
const SAMPLE: u32 = 9;
const MMAP2: u32 = 10;
const LOST_SAMPLES: u32 = 13;
const HEADER_ATTR: u32 = 64;
const HEADER_FEATURE: u32 = 80;
const COMPRESSED: u32 = 81;

// What samples have.
const IP: u64 = 1 << 0;
const TID: u64 = 1 << 1;
const TIME: u64 = 1 << 2;
const ADDR: u64 = 1 << 3;
const READ: u64 = 1 << 4;
const CALLCHAIN: u64 = 1 << 5;
const ID: u64 = 1 << 6;
const CPU: u64 = 1 << 7;
const PERIOD: u64 = 1 << 8;
const STREAM_ID: u64 = 1 << 9;
const RAW: u64 = 1 << 10;
const BRANCH_STACK: u64 = 1 << 11;
const REGS_USER: u64 = 1 << 12;
const STACK_USER: u64 = 1 << 13;
const IDENTIFIER: u64 = 1 << 16;

/// Branch stacks have an index, with this bit of their type.
const BRANCH_HW_INDEX: u64 = 1 << 17;

// The registers of x86-64 that samples may have, by bit.
const REG_BP: u32 = 6;
const REG_SP: u32 = 7;
const REG_IP: u32 = 8;
/// The registers' ABI: 64-bit.
const ABI_64: u64 = 2;

// Features.
const BUILD_ID: usize = 2;
const EVENT_DESC: usize = 12;

const MISC_CPUMODE: u16 = 7;
const MISC_KERNEL: u16 = 1;
const MISC_MMAP_DATA: u16 = 1 << 13;
const MISC_COMM_EXEC: u16 = 1 << 13;
const MISC_MMAP_BUILD_ID: u16 = 1 << 14;
const MISC_BUILD_ID_SIZE: u16 = 1 << 15;

/// Call chains have these between the kernel's frames and the program's.
const CONTEXT_KERNEL: u64 = -128i64 as u64;
const CONTEXT_USER: u64 = -512i64 as u64;
const CONTEXT_MAX: u64 = -4095i64 as u64;

/// Little-endian numbers in `bytes`.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn u16(&self, at: usize) -> Result<u16> {
        let bytes = self.0.get(at..at + 2).context("the file is cut short")?;
        Ok(u16::from_le_bytes(bytes.try_into()?))
    }
    fn u32(&self, at: usize) -> Result<u32> {
        let bytes = self.0.get(at..at + 4).context("the file is cut short")?;
        Ok(u32::from_le_bytes(bytes.try_into()?))
    }
    fn u64(&self, at: usize) -> Result<u64> {
        let bytes = self.0.get(at..at + 8).context("the file is cut short")?;
        Ok(u64::from_le_bytes(bytes.try_into()?))
    }
    /// The text up to the first NUL from `at`.
    fn text(&self, at: usize) -> String {
        let bytes = self.0.get(at..).unwrap_or_default();
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    }
}

#[derive(Debug, Clone, Default)]
struct Attr {
    kind: u32,
    config: u64,
    sample_type: u64,
    read_format: u64,
    /// Whether other records end with the thread, time and so on.
    sample_id_all: bool,
    branch_sample_type: u64,
    /// Which registers of the program samples have, by bit.
    sample_regs_user: u64,
    name: Option<String>,
}

impl Attr {
    fn parse(bytes: &[u8]) -> Result<Attr> {
        let b = Bytes(bytes);
        Ok(Attr {
            kind: b.u32(0)?,
            config: b.u64(8)?,
            sample_type: b.u64(24)?,
            read_format: b.u64(32)?,
            sample_id_all: b.u64(40)? & (1 << 18) != 0,
            // Newer than the first version.
            branch_sample_type: b.u64(72).unwrap_or(0),
            sample_regs_user: b.u64(80).unwrap_or(0),
            name: None,
        })
    }

    /// Its size in a file.
    fn size(bytes: &[u8]) -> Result<usize> {
        // The first version had no size.
        Ok(match Bytes(bytes).u32(4)? {
            0 => 64,
            size => size as usize,
        })
    }

    fn name(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        const HARDWARE: [&str; 10] = [
            "cycles",
            "instructions",
            "cache-references",
            "cache-misses",
            "branches",
            "branch-misses",
            "bus-cycles",
            "stalled-cycles-frontend",
            "stalled-cycles-backend",
            "ref-cycles",
        ];
        const SOFTWARE: [&str; 6] = [
            "cpu-clock",
            "task-clock",
            "page-faults",
            "context-switches",
            "cpu-migrations",
            "minor-faults",
        ];
        let known = match self.kind {
            0 => HARDWARE.get(self.config as usize),
            1 => SOFTWARE.get(self.config as usize),
            _ => None,
        };
        known.map_or_else(
            || format!("event {}:{}", self.kind, self.config),
            |name| (*name).to_owned(),
        )
    }
}

/// Where a binary was loaded in a process.
#[derive(Debug, Clone)]
struct Map {
    start: u64,
    end: u64,
    offset: u64,
    image: usize,
}

/// A binary, and what it says, once it was read.
struct ImageSlot {
    path: String,
    build_id: Option<Vec<u8>>,
    loaded: Option<Option<Image>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ThreadId {
    Thread(u32),
    /// Each CPU has an idle thread, all with id 0.
    Idle(u32),
}

/// Where an address is, and the address to look up there.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Where {
    Kernel(u64),
    /// In an image, at an offset of its file.
    Image(usize, u64),
    /// In code that a JIT compiler wrote, maybe named in a perf map.
    Jit(u32, u64),
}

struct Sample {
    event: usize,
    pid: u32,
    thread: ThreadId,
    time: Option<u64>,
    /// Outermost first.
    frames: Vec<Where>,
}

/// The records of the file, and what they say.
#[derive(Default)]
struct Recording {
    attrs: Vec<Attr>,
    /// Which attribute each id is of.
    ids: HashMap<u64, usize>,
    images: Vec<ImageSlot>,
    image_ids: HashMap<(String, Option<Vec<u8>>), usize>,
    /// Build ids of binaries, from the features of the file.
    build_ids: HashMap<String, Vec<u8>>,
    maps: HashMap<u32, Vec<Map>>,
    commands: HashMap<u32, String>,
    names: HashMap<ThreadId, String>,
    /// Where the kernel's `_text` was.
    kernel_text: Option<u64>,
    samples: Vec<Sample>,
    lost: u64,
    compressed: bool,
    /// How to unwind from addresses of images, as they say.
    rules: HashMap<(usize, u64), Option<Rule>>,
}

impl Recording {
    fn image(&mut self, path: String, build_id: Option<Vec<u8>>) -> usize {
        let key = (path.clone(), build_id.clone());
        let next = self.images.len();
        let id = *self.image_ids.entry(key).or_insert(next);
        if id == next {
            self.images.push(ImageSlot { path, build_id, loaded: None });
        }
        id
    }

    fn feature(&mut self, feature: usize, data: &[u8]) -> Result<()> {
        let b = Bytes(data);
        match feature {
            EVENT_DESC => {
                let (count, attr_size) = (b.u32(0)? as usize, b.u32(4)? as usize);
                let mut at = 8;
                for _ in 0..count {
                    let attr = Attr::parse(data.get(at..).context("cut short")?)?;
                    at += attr_size;
                    let ids = b.u32(at)? as usize;
                    let length = b.u32(at + 4)? as usize;
                    let name = b.text(at + 8);
                    at += 8 + length;
                    for i in 0..ids {
                        let id = b.u64(at + 8 * i)?;
                        if let Some(&index) = self.ids.get(&id) {
                            self.attrs[index].name.get_or_insert(name.clone());
                        }
                    }
                    // Without ids, they are in order.
                    if ids == 0 && self.attrs.len() == count {
                        let index = self.attrs.iter().position(|a| a.name.is_none());
                        let same = index.filter(|&i| self.attrs[i].config == attr.config);
                        if let Some(i) = same {
                            self.attrs[i].name = Some(name.clone());
                        }
                    }
                    at += 8 * ids;
                }
            }
            BUILD_ID => {
                let mut at = 0;
                while at + 8 <= data.len() {
                    let (misc, size) = (b.u16(at + 4)?, b.u16(at + 6)? as usize);
                    if size < 36 {
                        break;
                    }
                    let id = &data[at + 12..at + 36];
                    let length =
                        if misc & MISC_BUILD_ID_SIZE != 0 { (id[20] as usize).min(20) } else { 20 };
                    let path = b.text(at + 36);
                    self.build_ids.insert(path, id[..length].to_vec());
                    at += size;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn record(&mut self, kind: u32, misc: u16, body: &[u8]) -> Result<()> {
        let b = Bytes(body);
        match kind {
            SAMPLE => self.sample(misc, body)?,
            MMAP | MMAP2 if misc & MISC_MMAP_DATA == 0 => {
                let pid = b.u32(0)?;
                let (start, length, offset) = (b.u64(8)?, b.u64(16)?, b.u64(24)?);
                let (path, build_id) = if kind == MMAP {
                    (b.text(32), None)
                } else if misc & MISC_MMAP_BUILD_ID != 0 {
                    let size = (body.get(32).copied().unwrap_or(0) as usize).min(20);
                    (b.text(64), body.get(36..36 + size).map(<[u8]>::to_vec))
                } else {
                    (b.text(64), None)
                };
                if path.starts_with("[kernel.kallsyms]") {
                    self.kernel_text = Some(offset);
                    return Ok(());
                }
                let build_id = build_id.or_else(|| self.build_ids.get(&path).cloned());
                let image = self.image(path, build_id);
                let map = Map { start, end: start + length, offset, image };
                self.maps.entry(pid).or_default().push(map);
            }
            COMM => {
                let (pid, tid) = (b.u32(0)?, b.u32(4)?);
                let name = b.text(8);
                if misc & MISC_COMM_EXEC != 0 {
                    // Other binaries run now.
                    self.maps.remove(&pid);
                }
                self.commands.insert(tid, name);
                self.commands.entry(pid).or_insert_with(|| b.text(8));
            }
            FORK => {
                let (pid, parent) = (b.u32(0)?, b.u32(4)?);
                if pid != parent
                    && let Some(maps) = self.maps.get(&parent).cloned()
                {
                    self.maps.insert(pid, maps);
                }
                let tid = b.u32(8)?;
                if let Some(name) = self.commands.get(&b.u32(12)?).cloned() {
                    self.commands.entry(tid).or_insert(name);
                }
            }
            LOST => self.lost += b.u64(8)?,
            LOST_SAMPLES => self.lost += b.u64(0)?,
            HEADER_ATTR => {
                let size = Attr::size(body)?;
                let attr = Attr::parse(body)?;
                let index = self.attrs.len();
                self.attrs.push(attr);
                for at in (size..body.len()).step_by(8) {
                    self.ids.insert(b.u64(at)?, index);
                }
            }
            HEADER_FEATURE => self.feature(b.u64(0)? as usize, &body[8.min(body.len())..])?,
            COMPRESSED => self.compressed = true,
            _ => {}
        }
        Ok(())
    }

    /// When the record was, if it says.
    fn time_of(&self, kind: u32, body: &[u8]) -> Option<u64> {
        let attr = self.attrs.first()?;
        let types = attr.sample_type;
        if types & TIME == 0 {
            return None;
        }
        let b = Bytes(body);
        if kind == SAMPLE {
            let before = [IDENTIFIER, IP, TID].iter().filter(|&&t| types & t != 0).count();
            return b.u64(8 * before).ok();
        }
        if !attr.sample_id_all || kind >= HEADER_ATTR {
            return None;
        }
        // At the end: the thread, time, id, stream id, CPU and identifier.
        let after = [ID, STREAM_ID, CPU, IDENTIFIER].iter().filter(|&&t| types & t != 0).count();
        b.u64(body.len().checked_sub(8 * (after + 1))?).ok()
    }

    fn sample(&mut self, misc: u16, body: &[u8]) -> Result<()> {
        let b = Bytes(body);
        let Some(first) = self.attrs.first() else { bail!("a sample comes before its event") };
        let event = if self.attrs.len() == 1 {
            0
        } else {
            let types = first.sample_type;
            let at = if types & IDENTIFIER != 0 {
                0
            } else {
                // All events have it at the same place.
                8 * [IP, TID, TIME, ADDR].iter().filter(|&&t| types & t != 0).count()
            };
            let id = b.u64(at)?;
            *self.ids.get(&id).unwrap_or(&0)
        };
        let attr = &self.attrs[event];
        let types = attr.sample_type;
        let mut at = 0;
        let mut take = |present: u64, size: usize| {
            let start = at;
            if types & present != 0 {
                at += size;
            }
            (types & present != 0).then_some(start)
        };
        take(IDENTIFIER, 8);
        let ip = take(IP, 8).map(|at| b.u64(at)).transpose()?;
        let tid_at = take(TID, 8);
        let time = take(TIME, 8).map(|at| b.u64(at)).transpose()?;
        take(ADDR, 8);
        take(ID, 8);
        take(STREAM_ID, 8);
        let cpu = take(CPU, 8).map(|at| b.u32(at)).transpose()?;
        take(PERIOD, 8);
        if types & READ != 0 {
            let format = attr.read_format;
            let extra = (format & 1 != 0) as usize + (format & 2 != 0) as usize;
            let each = 1 + (format & 4 != 0) as usize + (format & 16 != 0) as usize;
            at += if format & 8 != 0 {
                let count = b.u64(at)? as usize;
                8 * (1 + extra + count * each)
            } else {
                8 * (extra + each)
            };
        }
        let mut chain = Vec::new();
        if types & CALLCHAIN != 0 {
            let count = b.u64(at)? as usize;
            for i in 0..count {
                chain.push(b.u64(at + 8 + 8 * i)?);
            }
            at += 8 + 8 * count;
        }
        if types & RAW != 0 {
            at += 4 + b.u32(at)? as usize;
        }
        if types & BRANCH_STACK != 0 {
            let count = b.u64(at)? as usize;
            let index = attr.branch_sample_type & BRANCH_HW_INDEX != 0;
            at += 8 + 8 * index as usize + 24 * count;
        }
        // With `perf record --call-graph dwarf`, the program's registers and
        // the top of its stack, from which to find its callers.
        let mut regs = None;
        if types & REGS_USER != 0 {
            let abi = b.u64(at)?;
            at += 8;
            let mask = attr.sample_regs_user;
            if abi == ABI_64 {
                let reg = |bit: u32| -> Option<u64> {
                    (mask & (1 << bit) != 0)
                        .then(|| (mask & ((1 << bit) - 1)).count_ones() as usize)
                        .and_then(|i| b.u64(at + 8 * i).ok())
                };
                regs = reg(REG_IP).zip(reg(REG_SP)).map(|(ip, sp)| (ip, sp, reg(REG_BP)));
            }
            if abi != 0 {
                at += 8 * mask.count_ones() as usize;
            }
        }
        let mut stack: &[u8] = &[];
        if types & STACK_USER != 0 {
            let size = b.u64(at)? as usize;
            if size != 0 {
                let used = b.u64(at + 8 + size)? as usize;
                stack = body.get(at + 8..at + 8 + used.min(size)).unwrap_or_default();
            }
        }
        let (pid, tid) = match tid_at {
            Some(at) => (b.u32(at)?, b.u32(at + 4)?),
            None => (0, 0),
        };
        let user = chain.iter().position(|&a| a == CONTEXT_USER);
        let walked = user.is_none_or(|i| chain.len() - i <= 2);
        if let Some(regs) = regs.filter(|_| walked && !stack.is_empty()) {
            chain.truncate(user.unwrap_or(chain.len()));
            chain.push(CONTEXT_USER);
            chain.extend(self.unwind(pid, regs, stack));
        } else if types & CALLCHAIN == 0
            && let Some(ip) = ip
        {
            let context = if misc & MISC_CPUMODE == MISC_KERNEL { CONTEXT_KERNEL } else { 0 };
            chain.extend([context, ip]);
        }
        let thread =
            if tid == 0 { ThreadId::Idle(cpu.unwrap_or(0)) } else { ThreadId::Thread(tid) };
        let command = self.commands.get(&tid).or_else(|| self.commands.get(&pid));
        if let Some(command) = command {
            self.names.insert(thread, command.clone());
        }
        let frames = self.frames(pid, &chain);
        self.samples.push(Sample { event, pid, thread, time, frames });
        Ok(())
    }

    /// The addresses of the program's frames, innermost first, from its
    /// registers (instruction, stack and frame pointers) and the top of its
    /// stack, which was at the stack pointer: as the binaries' call frame
    /// information says, or else by frame pointers.
    fn unwind(&mut self, pid: u32, regs: (u64, u64, Option<u64>), stack: &[u8]) -> Vec<u64> {
        let (mut ip, mut sp, mut bp) = regs;
        let top = regs.1;
        let read = |address: u64| -> Option<u64> {
            let at = usize::try_from(address.checked_sub(top)?).ok()?;
            Some(u64::from_le_bytes(stack.get(at..at + 8)?.try_into().ok()?))
        };
        let mut found = vec![ip];
        for depth in 0..256 {
            let maps = self.maps.get(&pid).map(Vec::as_slice).unwrap_or_default();
            let Some(map) = maps.iter().rev().find(|m| ip >= m.start && ip < m.end).cloned() else {
                break;
            };
            // Return addresses are after the call, maybe in another function.
            let probe = if depth == 0 { ip } else { ip - 1 };
            let offset = probe - map.start + map.offset;
            let slot = &mut self.images[map.image];
            let image = slot.loaded.get_or_insert_with(|| {
                Image::load(Path::new(&slot.path), slot.build_id.as_deref())
            });
            let rule = match image {
                Some(image) => *self.rules.entry((map.image, offset)).or_insert_with(|| {
                    image.address(offset).and_then(|address| image.rule(address))
                }),
                None => None,
            };
            let next = match rule {
                Some(Rule { ra: None, .. }) => break,
                Some(Rule { cfa_from_bp, cfa_offset, ra: Some(ra), bp: saved }) => {
                    let base = if cfa_from_bp { bp } else { Some(sp) };
                    let Some(cfa) = base.map(|base| base.wrapping_add_signed(cfa_offset)) else {
                        break;
                    };
                    let caller_bp = match saved {
                        Some(saved) => read(cfa.wrapping_add_signed(saved)),
                        None => bp,
                    };
                    read(cfa.wrapping_add_signed(ra)).map(|ra| (ra, cfa, caller_bp))
                }
                // Without call frame information, as frame pointers say.
                None => bp.filter(|&bp| bp >= sp).and_then(|frame| {
                    Some((read(frame.checked_add(8)?)?, frame + 16, read(frame)))
                }),
            };
            let Some((ra, cfa, caller_bp)) = next else { break };
            if ra == 0 || cfa <= sp {
                break;
            }
            (ip, sp, bp) = (ra, cfa, caller_bp);
            found.push(ip);
        }
        found
    }

    /// Where the addresses of a call chain are, outermost first. Each is
    /// that of the call to the next, but the first of each part.
    fn frames(&self, pid: u32, chain: &[u64]) -> Vec<Where> {
        let mut frames = Vec::new();
        let (mut kernel, mut first) = (false, true);
        for &address in chain {
            if address >= CONTEXT_MAX {
                kernel = address == CONTEXT_KERNEL;
                first = true;
                continue;
            }
            // A return address is after the call.
            let probe = if first { address } else { address.saturating_sub(1) };
            first = false;
            let place = if kernel || address >= 0xffff_8000_0000_0000 {
                Where::Kernel(probe)
            } else {
                let maps = self.maps.get(&pid).map(Vec::as_slice).unwrap_or_default();
                let map = maps.iter().rev().find(|m| address >= m.start && address < m.end);
                match map {
                    Some(map) if self.images[map.image].path.starts_with("//anon") => {
                        Where::Jit(pid, probe)
                    }
                    Some(map) => Where::Image(map.image, probe - map.start + map.offset),
                    None => Where::Jit(pid, probe),
                }
            };
            frames.push(place);
        }
        frames.reverse();
        frames
    }
}

/// Read the header and features of a file, or `None` for a stream.
fn read_header(recording: &mut Recording, bytes: &[u8]) -> Result<Option<(usize, usize)>> {
    let b = Bytes(bytes);
    let header_size = b.u64(8)? as usize;
    if header_size == 16 {
        return Ok(None);
    }
    let attr_size = b.u64(16)? as usize;
    let (attrs_at, attrs_size) = (b.u64(24)? as usize, b.u64(32)? as usize);
    let (data_at, data_size) = (b.u64(40)? as usize, b.u64(48)? as usize);
    if attr_size == 0 {
        bail!("the file has no events");
    }
    for at in (attrs_at..attrs_at + attrs_size).step_by(attr_size) {
        let attr = Attr::parse(bytes.get(at..).context("the file is cut short")?)?;
        let index = recording.attrs.len();
        recording.attrs.push(attr);
        let (ids_at, ids_size) = (b.u64(at + attr_size - 16)?, b.u64(at + attr_size - 8)?);
        for id_at in (ids_at..ids_at + ids_size).step_by(8) {
            recording.ids.insert(b.u64(id_at as usize)?, index);
        }
    }
    // Sections of features, in the order of their bits, after the records.
    let mut section = data_at + data_size;
    for feature in 0..256 {
        let word = b.u64(72 + 8 * (feature / 64))?;
        if word & (1 << (feature % 64)) == 0 {
            continue;
        }
        let (at, size) = (b.u64(section)? as usize, b.u64(section + 8)? as usize);
        section += 16;
        if let Some(data) = bytes.get(at..at + size) {
            // A feature that can't be read only lacks.
            let _ = recording.feature(feature, data);
        }
    }
    Ok(Some((data_at, data_at + data_size)))
}

/// The names of functions that a JIT compiler wrote, by address.
type JitNames = Box<dyn Fn(u64) -> Option<String>>;

/// The functions of each place, and their frames, outermost first.
struct Namer {
    kernel: Option<Option<Kernel>>,
    kernel_text: Option<u64>,
    jit: HashMap<u32, Option<JitNames>>,
    frames: HashMap<Where, Vec<Frame>>,
    /// Binaries that were not found.
    missing: BTreeMap<String, ()>,
    unnamed_kernel: bool,
    /// The file of each function, by name and binary, as first found.
    files: HashMap<(String, Option<String>), Option<String>>,
}

impl Namer {
    fn frames(
        &mut self,
        place: Where,
        images: &mut [ImageSlot],
        builder: &mut Builder,
    ) -> &[Frame] {
        if !self.frames.contains_key(&place) {
            let funcs = self.funcs(place, images);
            let library = match place {
                Where::Image(image, _) if !images[image].path.starts_with('[') => {
                    let slot = &images[image];
                    let hex = |id: &Vec<u8>| id.iter().map(|b| format!("{b:02x}")).collect();
                    // Without the binary, addresses are offsets in its file.
                    let found = slot.loaded.as_ref().is_some_and(Option::is_some);
                    Some(builder.library(Library {
                        path: slot.path.clone(),
                        build_id: slot.build_id.as_ref().map(hex),
                        loaded: (!found).then_some((0, 0)),
                    }))
                }
                _ => None,
            };
            let mut frames = Vec::new();
            for (func, line, address) in funcs.into_iter().rev() {
                let id = builder.func(Func { library, ..func });
                if let Some(line) = line {
                    builder.saw_line(id, line);
                }
                frames.push(Frame { func: id, line, address, category: None });
            }
            self.frames.insert(place, frames);
        }
        &self.frames[&place]
    }

    /// The functions at `place`, innermost first, with their lines.
    fn funcs(
        &mut self,
        place: Where,
        images: &mut [ImageSlot],
    ) -> Vec<(Func, Option<u32>, Option<u64>)> {
        let func = |name: String, group: Option<String>, kind| Func {
            name,
            kind,
            group,
            ..Func::default()
        };
        match place {
            Where::Kernel(address) => {
                let text = self.kernel_text;
                let kernel = self.kernel.get_or_insert_with(|| Kernel::load(text));
                let found = kernel.as_ref().and_then(|kernel| kernel.find(address));
                let (name, group) = match found {
                    Some((name, module)) => {
                        (name.to_owned(), module.map_or("kernel".to_owned(), |m| format!("[{m}]")))
                    }
                    None => {
                        self.unnamed_kernel = true;
                        ("[kernel]".to_owned(), "kernel".to_owned())
                    }
                };
                vec![(func(name, Some(group), Kind::Foreign), None, Some(address))]
            }
            Where::Image(image, offset) => {
                let slot = &mut images[image];
                let group =
                    Path::new(&slot.path).file_name().map(|n| n.to_string_lossy().into_owned());
                let loaded = slot.loaded.get_or_insert_with(|| {
                    Image::load(Path::new(&slot.path), slot.build_id.as_deref())
                });
                let Some(loaded) = loaded else {
                    if !slot.path.starts_with('[') {
                        self.missing.insert(slot.path.clone(), ());
                    }
                    let name = format!("[{}]", group.as_deref().unwrap_or("unknown"));
                    return vec![(func(name, group, Kind::Unknown), None, Some(offset))];
                };
                let address = loaded.address(offset).unwrap_or(offset);
                let places = loaded.places(address);
                if places.is_empty() {
                    let name = format!("[{}]", group.as_deref().unwrap_or("unknown"));
                    return vec![(func(name, group, Kind::Unknown), None, Some(address))];
                }
                let files = &mut self.files;
                let funcs = places.into_iter().map(|Place { name, file, line }| {
                    // Debugging information may say of some addresses only
                    // the line of what was inlined there.
                    let known = files.entry((name.clone(), group.clone())).or_insert(file.clone());
                    let line = line.filter(|_| *known == file);
                    let func =
                        Func { file: known.clone(), ..func(name, group.clone(), Kind::Code) };
                    (func, line, Some(address))
                });
                funcs.collect()
            }
            Where::Jit(pid, address) => {
                let map = self
                    .jit
                    .entry(pid)
                    .or_insert_with(|| perf_map(pid).map(|f| Box::new(f) as JitNames));
                match map.as_ref().and_then(|map| map(address)) {
                    Some(name) => {
                        vec![(func(name, Some("JIT".into()), Kind::Code), None, Some(address))]
                    }
                    None => {
                        vec![(func("[unknown]".into(), None, Kind::Unknown), None, Some(address))]
                    }
                }
            }
        }
    }
}

pub fn read(bytes: &[u8], options: &Options) -> Result<Option<Profile>> {
    if !bytes.starts_with(MAGIC) {
        if bytes.starts_with(b"2ELIFREP") {
            bail!("perf.data files of big-endian computers can't be read");
        }
        return Ok(None);
    }
    let mut recording = Recording::default();
    let (start, end) = read_header(&mut recording, bytes)?.unwrap_or((16, bytes.len()));
    let b = Bytes(bytes);
    let mut at = start;
    // Records are written in rounds, a buffer of each CPU at a time, and must
    // be put in order of time: a process may start after its binaries load.
    let mut records = Vec::new();
    while at + 8 <= end.min(bytes.len()) {
        let (kind, misc, size) = (b.u32(at)?, b.u16(at + 4)?, b.u16(at + 6)? as usize);
        if size < 8 {
            bail!("a record at {at} has no size");
        }
        let body = bytes.get(at + 8..at + size).context("the file is cut short")?;
        if matches!(kind, HEADER_ATTR | HEADER_FEATURE) {
            recording.record(kind, misc, body)?;
        } else {
            records.push((at, kind, misc, body));
        }
        at += size;
    }
    let mut last = 0;
    let mut timed: Vec<_> = records
        .into_iter()
        .map(|record| {
            last = recording.time_of(record.1, record.3).unwrap_or(last);
            (last, record)
        })
        .collect();
    timed.sort_by_key(|(time, _)| *time);
    for (_, (at, kind, misc, body)) in timed {
        recording
            .record(kind, misc, body)
            .with_context(|| format!("can't read the record at {at}"))?;
    }
    if recording.samples.is_empty() {
        if recording.compressed {
            bail!(
                "its records are compressed (perf record -z), which this can't read: perf script can"
            );
        }
        bail!("this profile has no samples");
    }
    build(recording, options).map(Some)
}

fn build(mut recording: Recording, options: &Options) -> Result<Profile> {
    // Events, most common first.
    let names: Vec<String> = recording.attrs.iter().map(|attr| event_name(&attr.name())).collect();
    let mut events: Vec<(String, usize)> = Vec::new();
    for sample in &recording.samples {
        let name = &names[sample.event];
        match events.iter_mut().find(|(known, _)| known == name) {
            Some((_, count)) => *count += 1,
            None => events.push((name.clone(), 1)),
        }
    }
    events.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if let Some(event) = &options.event {
        let Some(i) = events.iter().position(|(name, _)| *name == event_name(event)) else {
            let known: Vec<_> = events.iter().map(|(name, _)| name.as_str()).collect();
            bail!("there is no event {event:?}, only {}", known.join(", "));
        };
        let chosen = events.remove(i);
        events.insert(0, chosen);
    }
    let event = events[0].0.clone();
    let mut samples = std::mem::take(&mut recording.samples);
    samples.retain(|sample| names[sample.event] == event);
    let timed = samples.iter().all(|sample| sample.time.is_some());
    if timed {
        samples.sort_by_key(|sample| sample.time);
    }
    let start = samples[0].time.unwrap_or(0);

    let mut builder = Builder::default();
    let mut namer = Namer {
        kernel: None,
        kernel_text: recording.kernel_text,
        jit: HashMap::new(),
        frames: HashMap::new(),
        missing: BTreeMap::new(),
        unnamed_kernel: false,
        files: HashMap::new(),
    };
    let mut threads: HashMap<ThreadId, usize> = HashMap::new();
    for sample in &samples {
        let count = threads.len();
        let index = *threads.entry(sample.thread).or_insert(count);
        if index == count {
            let command = recording.names.get(&sample.thread).map_or("?", String::as_str);
            let mut thread = Thread::default();
            match sample.thread {
                ThreadId::Thread(tid) => {
                    thread.name = format!("{command} {tid}");
                    thread.tid = Some(tid.to_string());
                    thread.pid = Some(sample.pid.to_string());
                }
                ThreadId::Idle(cpu) => thread.name = format!("{command}, CPU {cpu}"),
            }
            builder.profile.threads.push(thread);
        }
        let mut stack = None;
        for &place in &sample.frames {
            let frames = namer.frames(place, &mut recording.images, &mut builder).to_vec();
            for frame in frames {
                stack = Some(builder.stack(stack, frame));
            }
        }
        let stack = stack.unwrap_or_else(|| {
            let func = Func { name: "[no stack]".into(), kind: Kind::Unknown, ..Func::default() };
            let func = builder.func(func);
            builder.stack(None, Frame { func, ..Frame::default() })
        });
        let thread = &mut builder.profile.threads[index];
        thread.stacks.push(Some(stack));
        if let Some(time) = sample.time.filter(|_| timed) {
            thread.times.push((time - start) as f64 / 1e6);
        }
    }
    let profile = &mut builder.profile;
    profile.format = "perf.data";
    profile.group_label = "library".into();
    let cpu = ["cycles", "cpu-cycles", "cpu-clock", "task-clock"];
    if cpu.iter().any(|name| event.starts_with(name)) {
        profile.mode = Mode::Cpu;
        let gap = profile.usual_gap().map(|gap| (gap * 1000.0).round() / 1000.0);
        profile.interval = gap.filter(|&gap| gap > 0.0);
        // A thread is only sampled while it runs, each time for an interval,
        // or for less if it started running since the sample before.
        if let Some(interval) = profile.interval {
            for thread in &mut profile.threads {
                let gaps = thread.times.iter().scan(None, |last: &mut Option<f64>, &time| {
                    let gap = last.map_or(interval, |last| time - last);
                    *last = Some(time);
                    Some(Some(gap.min(interval)))
                });
                thread.cpu = gaps.collect();
            }
        }
    }
    // The program, if one ran.
    let mut pids =
        samples.iter().filter(|s| matches!(s.thread, ThreadId::Thread(_))).map(|s| s.pid);
    if let Some(pid) = pids.next()
        && pids.all(|other| other == pid)
    {
        profile.product = recording.commands.get(&pid).cloned();
    }
    profile.events = events;
    if recording.lost > 0 {
        profile.warnings.push(format!("perf lost {} samples", recording.lost));
    }
    if !namer.missing.is_empty() {
        let missing: Vec<&String> = namer.missing.keys().collect();
        let shown: Vec<&str> = missing.iter().take(3).map(|path| path.as_str()).collect();
        let more = missing.len().saturating_sub(3);
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        profile.warnings.push(format!(
            "functions of binaries not found are unnamed: {}{more}",
            shown.join(", ")
        ));
    }
    if namer.unnamed_kernel {
        profile.warnings.push(
            "the kernel's functions are unnamed: it is not the kernel running, or its addresses are hidden"
                .into(),
        );
    }
    builder.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[inline(never)]
    fn probe() -> u64 {
        std::hint::black_box(2)
    }

    /// Where this test's code is loaded: its start, end and file offset.
    fn own_map(address: u64) -> (u64, u64, u64, String) {
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let found = maps.lines().find_map(|line| {
            let words: Vec<_> = line.split_whitespace().collect();
            let (start, end) = words[0].split_once('-')?;
            let (start, end) =
                (u64::from_str_radix(start, 16).ok()?, u64::from_str_radix(end, 16).ok()?);
            let offset = u64::from_str_radix(words[2], 16).ok()?;
            (address >= start && address < end && words.get(5) == Some(&exe.as_str()))
                .then_some((start, end, offset))
        });
        let (start, end, offset) = found.expect("the test is in its binary");
        (start, end, offset, exe)
    }

    fn record(kind: u32, misc: u16, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(kind.to_le_bytes());
        out.extend(misc.to_le_bytes());
        out.extend(((body.len() + 8) as u16).to_le_bytes());
        out.extend(body);
        out
    }

    fn u32s(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn u64s(values: &[u64]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// Text padded with NULs to 8 bytes.
    fn text(text: &str) -> Vec<u8> {
        let mut out = text.as_bytes().to_vec();
        out.resize((text.len() / 8 + 1) * 8, 0);
        out
    }

    const TYPES: u64 = IP | TID | TIME | CPU | PERIOD | CALLCHAIN;

    /// The attributes of cpu-clock, with what samples have.
    fn attr() -> Vec<u8> {
        attr_with(TYPES, 0)
    }

    /// The same, with other things in samples, and these registers.
    fn attr_with(types: u64, registers: u64) -> Vec<u8> {
        let mut attr = vec![0u8; 128];
        attr[0..4].copy_from_slice(&1u32.to_le_bytes());
        attr[4..8].copy_from_slice(&128u32.to_le_bytes());
        attr[24..32].copy_from_slice(&types.to_le_bytes());
        attr[40..48].copy_from_slice(&(1u64 << 18).to_le_bytes());
        attr[80..88].copy_from_slice(&registers.to_le_bytes());
        attr
    }

    /// Records of a process that starts running this test's binary, which
    /// has `address`, at times from 1000 ns.
    fn process(address: u64) -> Vec<u8> {
        let (start, end, offset, exe) = own_map(address);
        // Ends of other records: the thread and time, and the CPU.
        let id = |time: u64| [u32s(&[42, 43]), u64s(&[time]), u32s(&[0, 0])].concat();
        let exec = record(COMM, MISC_COMM_EXEC, &[u32s(&[42, 43]), text("app"), id(1000)].concat());
        let mut mmap = [u32s(&[42, 43]), u64s(&[start, end - start, offset])].concat();
        mmap.extend(u32s(&[0, 0]));
        mmap.extend(u64s(&[0, 0]));
        mmap.extend(u32s(&[5, 2]));
        mmap.extend(text(&exe));
        mmap.extend(id(2000));
        // Out of order, as perf may write them.
        [record(MMAP2, 2, &mmap), exec].concat()
    }

    /// Records of a process that runs this test's binary, at times from
    /// 1000 ns, and a sample in it and in the kernel.
    fn records(address: u64) -> Vec<u8> {
        let sample = |time: u64, chain: &[u64]| {
            let mut body = u64s(&[chain[chain.len() - 1]]);
            body.extend(u32s(&[42, 43]));
            body.extend(u64s(&[time]));
            body.extend(u32s(&[1, 0]));
            body.extend(u64s(&[1_000_000, chain.len() as u64]));
            body.extend(u64s(chain));
            record(SAMPLE, 2, &body)
        };
        let mut out = process(address);
        out.extend(sample(3000, &[-512i64 as u64, address]));
        out.extend(sample(
            4_003_000,
            &[CONTEXT_KERNEL, 0xffff_ffff_8100_0000, -512i64 as u64, address],
        ));
        out
    }

    fn file(records: &[u8]) -> Vec<u8> {
        file_with(attr(), records)
    }

    fn file_with(attr: Vec<u8>, records: &[u8]) -> Vec<u8> {
        let attr_at = 104u64;
        let ids_at = attr_at + 144;
        let data_at = ids_at;
        let mut out = MAGIC.to_vec();
        out.extend(u64s(&[104, 144, attr_at, 144, data_at, records.len() as u64, 0, 0]));
        out.extend(u64s(&[0, 0, 0, 0]));
        out.extend(attr);
        out.extend(u64s(&[ids_at, 0]));
        out.extend(records);
        out
    }

    fn names(profile: &Profile) -> Vec<String> {
        let thread = &profile.threads[0];
        let stacks = thread.stacks.iter().map(|stack| {
            let frames = profile.stacks.items(stack.unwrap());
            let names = frames
                .iter()
                .map(|&f| &*profile.funcs[profile.frames[f as usize].func as usize].name);
            let names: Vec<_> = names.map(|name| name.rsplit("::").next().unwrap()).collect();
            names.join(";")
        });
        stacks.collect()
    }

    #[inline(never)]
    fn callee() -> u64 {
        std::hint::black_box(3)
    }

    #[inline(never)]
    fn caller() -> u64 {
        callee() + std::hint::black_box(1)
    }

    /// With `--call-graph dwarf`: the program's frames from its registers and
    /// stack, here as at the start of `callee`, called from `caller`.
    #[test]
    fn dwarf_stacks() {
        let ip = callee as fn() -> u64 as usize as u64;
        let ra = caller as fn() -> u64 as usize as u64 + 1;
        let (sp, bp) = (0x7fff_0000_0000, 0x7fff_0000_0100);
        let types = IP | TID | TIME | CPU | PERIOD | CALLCHAIN | REGS_USER | STACK_USER;
        let registers = 1 << REG_BP | 1 << REG_SP | 1 << REG_IP;
        let mut body = u64s(&[ip]);
        body.extend(u32s(&[42, 43]));
        body.extend(u64s(&[3000]));
        body.extend(u32s(&[1, 0]));
        // The period, a call chain of the kernel's frames only, the registers
        // by bit and the stack, with the return address on its top.
        body.extend(u64s(&[1_000_000, 0, ABI_64, bp, sp, ip, 8, ra, 8]));
        let mut records = process(ip);
        records.extend(record(SAMPLE, 2, &body));
        let bytes = file_with(attr_with(types, registers), &records);
        let profile = read(&bytes, &Options::default()).unwrap().unwrap();
        assert_eq!(names(&profile), ["caller;callee"]);
    }

    #[test]
    fn files() {
        let address = probe as fn() -> u64 as usize as u64;
        let profile = read(&file(&records(address)), &Options::default()).unwrap().unwrap();
        assert_eq!(profile.format, "perf.data");
        assert_eq!(profile.events, [("cpu-clock".to_owned(), 2)]);
        assert_eq!((profile.mode, profile.interval), (Mode::Cpu, Some(4.0)));
        let thread = &profile.threads[0];
        assert_eq!(
            (thread.name.as_str(), thread.tid.as_deref(), thread.pid.as_deref()),
            ("app 43", Some("43"), Some("42"))
        );
        assert_eq!(thread.times, [0.0, 4.0]);
        // The kernel's function, if it can be seen, or else as unknown.
        let names = names(&profile);
        assert_eq!(names[0], "probe");
        assert!(names[1].starts_with("probe;"), "{names:?}");
        let func = profile.funcs.iter().find(|f| f.name.ends_with("probe")).unwrap();
        assert!(func.file.as_deref().unwrap().ends_with("perf_data.rs"));
        assert_eq!(
            func.group.as_deref(),
            std::env::current_exe().unwrap().file_name().and_then(|n| n.to_str())
        );
    }

    #[test]
    fn streams() {
        // `perf record -o -`: records only, with the attributes among them.
        let address = probe as fn() -> u64 as usize as u64;
        let mut bytes = MAGIC.to_vec();
        bytes.extend(u64s(&[16]));
        bytes.extend(record(HEADER_ATTR, 0, &[attr(), u64s(&[7])].concat()));
        bytes.extend(records(address));
        let profile = read(&bytes, &Options::default()).unwrap().unwrap();
        assert_eq!(names(&profile)[0], "probe");
    }

    #[test]
    fn others() {
        assert!(read(b"not perf", &Options::default()).unwrap().is_none());
        let compressed = file(&record(COMPRESSED, 0, &[0; 8]));
        let error = read(&compressed, &Options::default()).unwrap_err().to_string();
        assert!(error.contains("perf record -z"), "{error}");
        let cut = file(&records(probe as fn() -> u64 as usize as u64));
        assert!(read(&cut[..cut.len() - 20], &Options::default()).is_err());
    }
}
