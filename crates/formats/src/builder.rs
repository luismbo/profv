//! What the readers share.

use anyhow::{Result, bail};
use model::{Frame, FrameId, Func, FuncId, Library, Profile, StackId};
use std::collections::HashMap;

/// A profile being read, whose functions and frames are unique.
#[derive(Default)]
pub struct Builder {
    pub profile: Profile,
    funcs: HashMap<Func, FuncId>,
    frames: HashMap<Frame, FrameId>,
    libraries: HashMap<Library, u32>,
}

impl Builder {
    pub fn func(&mut self, func: Func) -> FuncId {
        if let Some(&id) = self.funcs.get(&func) {
            return id;
        }
        let id = self.profile.funcs.len() as FuncId;
        self.profile.funcs.push(func.clone());
        self.funcs.insert(func, id);
        id
    }

    pub fn library(&mut self, library: Library) -> u32 {
        *self.libraries.entry(library).or_insert_with_key(|library| {
            self.profile.libraries.push(library.clone());
            (self.profile.libraries.len() - 1) as u32
        })
    }

    pub fn frame(&mut self, frame: Frame) -> FrameId {
        *self.frames.entry(frame).or_insert_with(|| {
            self.profile.frames.push(frame);
            (self.profile.frames.len() - 1) as FrameId
        })
    }

    pub fn stack(&mut self, prefix: Option<StackId>, frame: Frame) -> StackId {
        let frame = self.frame(frame);
        self.profile.stacks.intern(prefix, frame)
    }

    /// Say that function `id` has `line`. Where functions start is unknown,
    /// but the first line seen is the closest to it.
    pub fn saw_line(&mut self, id: FuncId, line: u32) {
        let known = &mut self.profile.funcs[id as usize].line;
        *known = Some(known.map_or(line, |known| known.min(line)));
    }

    /// Check the profile, and set its range to that of its samples and
    /// markers, unless it is known.
    pub fn finish(self) -> Result<Profile> {
        let mut profile = self.profile;
        if profile.threads.iter().all(|t| t.stacks.iter().all(Option::is_none)) {
            bail!("this profile has no samples");
        }
        profile.markers.sort_by(|a, b| a.start.total_cmp(&b.start));
        if profile.range.is_empty() && profile.is_timed() {
            let samples = profile
                .threads
                .iter()
                .flat_map(|t| t.times.first().into_iter().chain(t.times.last()));
            let markers = profile.markers.iter().flat_map(|m| [Some(m.start), m.end]).flatten();
            let (mut start, mut end) = (f64::INFINITY, f64::NEG_INFINITY);
            for time in samples.copied().chain(markers) {
                start = start.min(time);
                end = end.max(time);
            }
            profile.range = start..end;
        }
        profile.find_starts();
        Ok(profile)
    }
}

/// `names`, with numbers added to those that are repeated.
pub fn unique(names: Vec<String>) -> Vec<String> {
    let mut seen: HashMap<String, u32> = HashMap::new();
    names
        .into_iter()
        .map(|name| {
            let uses = seen.entry(name.clone()).or_default();
            *uses += 1;
            if *uses > 1 { format!("{name} <{uses}>") } else { name }
        })
        .collect()
}

pub fn bytes_text(bytes: f64) -> String {
    let units = ["B", "kB", "MB", "GB", "TB"];
    let (mut value, mut unit) = (bytes, 0);
    while value.abs() >= 1000.0 && unit < units.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 { format!("{value:.0} B") } else { format!("{value:.1} {}", units[unit]) }
}
