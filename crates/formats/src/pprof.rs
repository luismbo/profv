//! Profiles of pprof, which Go writes, and many other profilers: protocol
//! buffers, usually compressed with gzip, as described in pprof's repository,
//! in proto/profile.proto.
//!
//! Each sample has its locations, innermost first, and a value of each type
//! of sample, such as "cpu" or "alloc_space". Each type becomes an event, and
//! samples are of the default type, unless another is chosen. Each location
//! has its lines, innermost first, of the functions inlined there. Samples
//! have no times. If they have a label "thread", they go in threads of that
//! name.

use crate::Options;
use crate::builder::{Builder, unique};
use anyhow::{Result, bail};
use model::{Frame, Func, Kind, Library, Mode, Profile, StackId, Thread, Unit};
use std::collections::HashMap;

/// A field of a message: its number, and its value.
enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    /// Fixed sizes, which pprof doesn't use.
    Other,
}

/// The fields of a message, or `None` if it is not one.
fn fields(mut bytes: &[u8]) -> Option<Vec<(u64, Field<'_>)>> {
    fn varint(bytes: &mut &[u8]) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = bytes.split_first()?;
            *bytes = rest;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
    let mut fields = Vec::new();
    while !bytes.is_empty() {
        let key = varint(&mut bytes)?;
        let (number, wire) = (key >> 3, key & 7);
        if number == 0 {
            return None;
        }
        let field = match wire {
            0 => Field::Varint(varint(&mut bytes)?),
            1 | 5 => {
                let size = if wire == 1 { 8 } else { 4 };
                bytes = bytes.get(size..)?;
                Field::Other
            }
            2 => {
                let size = usize::try_from(varint(&mut bytes)?).ok()?;
                let (field, rest) = (bytes.get(..size)?, bytes.get(size..)?);
                bytes = rest;
                Field::Bytes(field)
            }
            _ => return None,
        };
        fields.push((number, field));
    }
    Some(fields)
}

/// The numbers of a repeated field, packed or not.
fn numbers(field: &Field, into: &mut Vec<u64>) -> Option<()> {
    match *field {
        Field::Varint(value) => into.push(value),
        Field::Bytes(mut bytes) => {
            while !bytes.is_empty() {
                let mut value = 0u64;
                let mut shift = 0;
                loop {
                    let (&byte, rest) = bytes.split_first()?;
                    bytes = rest;
                    value |= u64::from(byte & 0x7f) << shift;
                    shift += 7;
                    if byte & 0x80 == 0 || shift >= 64 {
                        break;
                    }
                }
                into.push(value);
            }
        }
        Field::Other => return None,
    }
    Some(())
}

fn int(field: &Field) -> u64 {
    if let Field::Varint(value) = field { *value } else { 0 }
}

#[derive(Default)]
struct Sample {
    locations: Vec<u64>,
    values: Vec<i64>,
    /// Labels with text: keys and values, as strings.
    labels: Vec<(u64, u64)>,
}

#[derive(Default)]
struct Location {
    mapping: u64,
    address: u64,
    /// Functions and lines, innermost first.
    lines: Vec<(u64, u64)>,
}

/// Where a binary was in memory.
#[derive(Default, Clone, Copy)]
struct Mapping {
    start: u64,
    offset: u64,
    file: u64,
    build_id: u64,
}

#[derive(Default)]
struct Function {
    name: u64,
    file: u64,
    start: u64,
}

#[derive(Default)]
struct Pprof<'a> {
    types: Vec<(u64, u64)>,
    samples: Vec<Sample>,
    mappings: HashMap<u64, Mapping>,
    /// That of the program itself, by convention the first.
    first_mapping: Option<u64>,
    locations: HashMap<u64, Location>,
    functions: HashMap<u64, Function>,
    strings: Vec<&'a [u8]>,
    period_type: Option<(u64, u64)>,
    period: i64,
    default_type: u64,
}

fn value_type(bytes: &[u8]) -> Option<(u64, u64)> {
    let (mut kind, mut unit) = (0, 0);
    for (number, field) in fields(bytes)? {
        match number {
            1 => kind = int(&field),
            2 => unit = int(&field),
            _ => {}
        }
    }
    Some((kind, unit))
}

fn bytes<'a>(field: &Field<'a>) -> Option<&'a [u8]> {
    if let Field::Bytes(bytes) = field { Some(bytes) } else { None }
}

/// The profile in `data`, or `None` if it is not one.
fn parse(data: &[u8]) -> Option<Pprof<'_>> {
    let mut pprof = Pprof::default();
    for (number, field) in fields(data)? {
        match number {
            1 => pprof.types.push(value_type(bytes(&field)?)?),
            2 => {
                let mut sample = Sample::default();
                for (number, field) in fields(bytes(&field)?)? {
                    match number {
                        1 => numbers(&field, &mut sample.locations)?,
                        2 => {
                            let mut values = Vec::new();
                            numbers(&field, &mut values)?;
                            sample.values.extend(values.into_iter().map(|value| value as i64));
                        }
                        3 => {
                            let (mut key, mut text) = (0, 0);
                            for (number, field) in fields(bytes(&field)?)? {
                                match number {
                                    1 => key = int(&field),
                                    2 => text = int(&field),
                                    _ => {}
                                }
                            }
                            if text != 0 {
                                sample.labels.push((key, text));
                            }
                        }
                        _ => {}
                    }
                }
                pprof.samples.push(sample);
            }
            3 => {
                let (mut id, mut mapping) = (0, Mapping::default());
                for (number, field) in fields(bytes(&field)?)? {
                    match number {
                        1 => id = int(&field),
                        2 => mapping.start = int(&field),
                        4 => mapping.offset = int(&field),
                        5 => mapping.file = int(&field),
                        6 => mapping.build_id = int(&field),
                        _ => {}
                    }
                }
                pprof.mappings.insert(id, mapping);
                pprof.first_mapping = pprof.first_mapping.or(Some(id));
            }
            4 => {
                let (mut id, mut location) = (0, Location::default());
                for (number, field) in fields(bytes(&field)?)? {
                    match number {
                        1 => id = int(&field),
                        2 => location.mapping = int(&field),
                        3 => location.address = int(&field),
                        4 => {
                            let (mut function, mut line) = (0, 0);
                            for (number, field) in fields(bytes(&field)?)? {
                                match number {
                                    1 => function = int(&field),
                                    2 => line = int(&field),
                                    _ => {}
                                }
                            }
                            location.lines.push((function, line));
                        }
                        _ => {}
                    }
                }
                pprof.locations.insert(id, location);
            }
            5 => {
                let (mut id, mut function) = (0, Function::default());
                for (number, field) in fields(bytes(&field)?)? {
                    match number {
                        1 => id = int(&field),
                        2 => function.name = int(&field),
                        4 => function.file = int(&field),
                        5 => function.start = int(&field),
                        _ => {}
                    }
                }
                pprof.functions.insert(id, function);
            }
            6 => pprof.strings.push(bytes(&field)?),
            11 => pprof.period_type = Some(value_type(bytes(&field)?)?),
            12 => pprof.period = int(&field) as i64,
            14 => pprof.default_type = int(&field),
            7..=13 => {}
            _ => return None,
        }
    }
    // The first string is always empty.
    (pprof.strings.first() == Some(&&b""[..]) && !pprof.types.is_empty()).then_some(pprof)
}

pub fn read(data: &[u8], options: &Options) -> Result<Option<Profile>> {
    let Some(pprof) = parse(data) else { return Ok(None) };
    let string = |i: u64| -> Result<String> {
        let Some(bytes) = pprof.strings.get(i as usize) else { bail!("there is no string {i}") };
        Ok(String::from_utf8_lossy(bytes).into_owned())
    };
    let mut names = Vec::new();
    for &(kind, unit) in &pprof.types {
        names.push((string(kind)?, string(unit)?));
    }
    // Events, as "type/unit" when types repeat.
    let events: Vec<String> = names.iter().map(|(kind, _)| kind.clone()).collect();
    let events = unique(events);
    let chosen = match &options.event {
        Some(event) => match events.iter().position(|name| name == event) {
            Some(i) => i,
            None => bail!("there is no event {event:?}: there are {}", events.join(", ")),
        },
        None => {
            let default =
                (pprof.default_type != 0).then(|| string(pprof.default_type)).transpose()?;
            let by_default =
                default.and_then(|name| names.iter().position(|(kind, _)| *kind == name));
            by_default.unwrap_or(names.len() - 1)
        }
    };
    let (kind, unit) = &names[chosen];
    let (unit, scale) = match unit.as_str() {
        "nanoseconds" => (Unit::Milliseconds, 1e-6),
        "microseconds" => (Unit::Milliseconds, 1e-3),
        "milliseconds" => (Unit::Milliseconds, 1.0),
        "seconds" => (Unit::Milliseconds, 1e3),
        "bytes" => (Unit::Bytes, 1.0),
        _ => (Unit::Samples, 1.0),
    };
    let mode = match kind.as_str() {
        "wall" => Mode::Time,
        "cpu" | "samples" => Mode::Cpu,
        kind if kind.starts_with("alloc") || kind.starts_with("inuse") => Mode::Alloc,
        _ => Mode::Unknown,
    };

    let mut builder = Builder::default();
    let mut frames: HashMap<(u64, usize), Frame> = HashMap::new();
    let mut stacks: HashMap<Vec<u64>, Option<StackId>> = HashMap::new();
    let mut threads: HashMap<String, usize> = HashMap::new();
    let thread_key = pprof.strings.iter().position(|s| *s == b"thread").map(|i| i as u64);
    let mut counts = vec![0usize; names.len()];
    for sample in &pprof.samples {
        for (count, value) in counts.iter_mut().zip(&sample.values) {
            *count += usize::from(*value != 0);
        }
        let value = sample.values.get(chosen).copied().unwrap_or(0);
        if value == 0 {
            continue;
        }
        let stack = match stacks.get(&sample.locations) {
            Some(&stack) => stack,
            None => {
                let mut stack = None;
                for &id in sample.locations.iter().rev() {
                    let Some(location) = pprof.locations.get(&id) else {
                        bail!("there is no location {id}")
                    };
                    let mapping = pprof.mappings.get(&location.mapping).filter(|m| m.file != 0);
                    let library = match mapping {
                        Some(mapping) => {
                            let file = string(mapping.file)?;
                            Some(file.rsplit('/').next().unwrap_or(&file).to_owned())
                        }
                        None => None,
                    };
                    let binary = match mapping {
                        Some(mapping) => {
                            let path = string(mapping.file)?;
                            let id = (mapping.build_id != 0)
                                .then(|| string(mapping.build_id))
                                .transpose()?
                                .filter(|id| !id.is_empty())
                                .filter(|id| id.bytes().all(|b| b.is_ascii_hexdigit()));
                            (!path.starts_with('[')).then(|| {
                                builder.library(Library {
                                    path,
                                    build_id: id,
                                    loaded: Some((mapping.start, mapping.offset)),
                                })
                            })
                        }
                        None => None,
                    };
                    let lines = location.lines.len().max(1);
                    for line in (0..lines).rev() {
                        let frame = match frames.get(&(id, line)) {
                            Some(&frame) => frame,
                            None => {
                                let frame = match location.lines.get(line) {
                                    Some(&(function, number)) => {
                                        let Some(f) = pprof.functions.get(&function) else {
                                            bail!("there is no function {function}");
                                        };
                                        let file =
                                            (f.file != 0).then(|| string(f.file)).transpose()?;
                                        // Packages tell more than the program.
                                        let package = package(&string(f.name)?);
                                        let own = location.mapping == 0
                                            || Some(location.mapping) == pprof.first_mapping;
                                        let group = if own {
                                            package.or_else(|| library.clone())
                                        } else {
                                            library.clone().or(package)
                                        };
                                        let name = string(f.name)?;
                                        let start = (f.start != 0).then_some(f.start as u32);
                                        let func = Func {
                                            name,
                                            kind: Kind::Code,
                                            group,
                                            file,
                                            line: start,
                                            library: binary,
                                            with_code: false,
                                        };
                                        let func = builder.func(func);
                                        let line = (number != 0).then_some(number as u32);
                                        let address = Some(location.address).filter(|&a| a != 0);
                                        Frame { func, line, address, category: None }
                                    }
                                    None => {
                                        let name = match &library {
                                            Some(library) => {
                                                format!("[{library}] {:#x}", location.address)
                                            }
                                            None => format!("{:#x}", location.address),
                                        };
                                        let func = Func {
                                            name,
                                            kind: Kind::Unknown,
                                            group: library.clone(),
                                            library: binary,
                                            ..Func::default()
                                        };
                                        Frame {
                                            func: builder.func(func),
                                            line: None,
                                            address: Some(location.address),
                                            category: None,
                                        }
                                    }
                                };
                                frames.insert((id, line), frame);
                                frame
                            }
                        };
                        stack = Some(builder.stack(stack, frame));
                    }
                }
                stacks.insert(sample.locations.clone(), stack);
                stack
            }
        };
        let label = thread_key.and_then(|key| sample.labels.iter().find(|&&(k, _)| k == key));
        let name = match label {
            Some(&(_, text)) => string(text)?,
            None => "all".into(),
        };
        let i = *threads.entry(name.clone()).or_insert_with(|| {
            builder.profile.threads.push(Thread { name, ..Thread::default() });
            builder.profile.threads.len() - 1
        });
        let thread = &mut builder.profile.threads[i];
        thread.stacks.push(stack);
        thread.weights.push(value as f64 * scale);
    }
    if builder.profile.threads.is_empty() {
        bail!("it has no samples of {kind}");
    }
    let mut events: Vec<(String, usize)> = events.into_iter().zip(counts).collect();
    let chosen = events.remove(chosen);
    events.insert(0, chosen);
    let profile = &mut builder.profile;
    profile.events = if events.len() > 1 { events } else { Vec::new() };
    profile.format = "pprof";
    profile.mode = mode;
    profile.unit = unit;
    if let Some((_, period_unit)) = pprof.period_type
        && string(period_unit)? == "nanoseconds"
        && pprof.period > 0
    {
        profile.interval = Some(pprof.period as f64 * 1e-6);
    }
    profile.group_label = "package".into();
    builder.finish().map(Some)
}

/// The package of a function of Go, named as "path/to/package.Function".
fn package(name: &str) -> Option<String> {
    let last = name.rfind('/').map_or(0, |i| i + 1);
    let dot = name[last..].find('.')?;
    Some(name[..last + dot].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write messages for tests.
    fn varint(mut value: u64, into: &mut Vec<u8>) {
        while value >= 0x80 {
            into.push(value as u8 | 0x80);
            value >>= 7;
        }
        into.push(value as u8);
    }

    fn message(fields: &[(u64, Value)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (number, value) in fields {
            match value {
                Value::N(n) => {
                    varint(number << 3, &mut out);
                    varint(*n, &mut out);
                }
                Value::B(bytes) => {
                    varint(number << 3 | 2, &mut out);
                    varint(bytes.len() as u64, &mut out);
                    out.extend(bytes);
                }
            }
        }
        out
    }

    enum Value {
        N(u64),
        B(Vec<u8>),
    }
    use Value::{B, N};

    fn packed(values: &[u64]) -> Value {
        let mut out = Vec::new();
        for &value in values {
            varint(value, &mut out);
        }
        B(out)
    }

    fn example() -> Vec<u8> {
        let strings = [
            "",
            "samples",
            "count",
            "cpu",
            "nanoseconds",
            "main.main",
            "main.go",
            "net/http.serve",
            "/bin/x",
            "thread",
            "worker",
        ];
        let mut fields: Vec<(u64, Value)> =
            strings.iter().map(|s| (6, B(s.as_bytes().to_vec()))).collect();
        fields.push((1, B(message(&[(1, N(1)), (2, N(2))]))));
        fields.push((1, B(message(&[(1, N(3)), (2, N(4))]))));
        fields.push((3, B(message(&[(1, N(1)), (5, N(8))]))));
        fields.push((5, B(message(&[(1, N(1)), (2, N(5)), (4, N(6)), (5, N(3))]))));
        fields.push((5, B(message(&[(1, N(2)), (2, N(7)), (4, N(6))]))));
        // serve inlined in main, then an address without lines.
        let lines = [B(message(&[(1, N(2)), (2, N(20))])), B(message(&[(1, N(1)), (2, N(5))]))];
        let mut location = vec![(1, N(1)), (2, N(1)), (3, N(0x100))];
        location.extend(lines.into_iter().map(|line| (4, line)));
        fields.push((4, B(message(&location))));
        fields.push((4, B(message(&[(1, N(2)), (2, N(1)), (3, N(0x200))]))));
        fields.push((2, B(message(&[(1, packed(&[2, 1])), (2, packed(&[3, 30_000_000]))]))));
        let label = B(message(&[(1, N(9)), (2, N(10))]));
        fields
            .push((2, B(message(&[(1, packed(&[1])), (2, packed(&[1, 10_000_000])), (3, label)]))));
        fields.push((2, B(message(&[(1, packed(&[1])), (2, packed(&[1, 0]))]))));
        fields.push((11, B(message(&[(1, N(3)), (2, N(4))]))));
        fields.push((12, N(10_000_000)));
        message(&fields)
    }

    fn rows(profile: &Profile, thread: usize) -> Vec<(f64, String)> {
        let thread = &profile.threads[thread];
        let name = |f: u32| profile.funcs[profile.frames[f as usize].func as usize].name.clone();
        (0..thread.stacks.len())
            .map(|i| {
                let names: Vec<_> =
                    profile.stacks.items(thread.stacks[i].unwrap()).into_iter().map(name).collect();
                (thread.weight(i), names.join(";"))
            })
            .collect()
    }

    #[test]
    fn samples() {
        let profile = read(&example(), &Options::default()).unwrap().unwrap();
        assert_eq!(rows(&profile, 0), [(30.0, "main.main;net/http.serve;[x] 0x200".to_owned())]);
        assert_eq!(rows(&profile, 1), [(10.0, "main.main;net/http.serve".to_owned())]);
        assert_eq!(profile.threads[1].name, "worker");
        assert_eq!(
            (profile.mode, profile.unit, profile.interval),
            (Mode::Cpu, Unit::Milliseconds, Some(10.0))
        );
        assert_eq!(profile.events, [("cpu".into(), 2), ("samples".into(), 3)]);
        let main = &profile.funcs[0];
        assert_eq!((main.group.as_deref(), main.line), (Some("main"), Some(3)));
        let samples =
            read(&example(), &Options { event: Some("samples".into()) }).unwrap().unwrap();
        assert_eq!(rows(&samples, 0).len() + rows(&samples, 1).len(), 3);
        assert!(read(&example(), &Options { event: Some("x".into()) }).is_err());
    }

    #[test]
    fn detection() {
        for text in ["main 3", "{\"a\": 1}", ""] {
            assert!(read(text.as_bytes(), &Options::default()).unwrap().is_none());
        }
        assert_eq!(package("example.com/a/b.(*T).f").as_deref(), Some("example.com/a/b"));
    }
}
