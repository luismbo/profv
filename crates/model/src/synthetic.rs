//! Made-up profiles, always the same for the same arguments, to test with.

use crate::{Frame, Func, FuncId, Profile, Thread};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 16) % n
    }
}

const FUNCS: u32 = 600;
const MAX_DEPTH: usize = 48;

/// A profile with a sample per millisecond in each thread.
pub fn profile(threads: usize, samples: usize) -> Profile {
    let verbs = ["parse", "read", "compile", "visit", "emit", "lookup", "hash", "alloc"];
    let nouns = ["token", "module", "expression", "symbol", "buffer", "scope", "node"];
    let mut profile = Profile { range: 0.0..samples as f64, ..Profile::default() };
    for i in 0..FUNCS as usize {
        let verb = verbs[i % verbs.len()];
        let noun = nouns[i / verbs.len() % nouns.len()];
        profile.funcs.push(Func {
            name: format!("{verb}_{noun}_{i}"),
            group: Some(noun.to_owned()),
            ..Func::default()
        });
        profile.frames.push(Frame { func: i as FuncId, ..Frame::default() });
    }
    for t in 0..threads {
        let mut random = Random(0x9e37_79b9_7f4a_7c15 ^ (t as u64 + 1));
        let mut thread = Thread { name: format!("thread-{t}"), ..Thread::default() };
        let mut stack = Vec::new();
        let mut idle = 0;
        for i in 0..samples {
            thread.times.push((i + 1) as f64);
            if idle > 0 {
                idle -= 1;
                thread.stacks.push(None);
                continue;
            }
            if random.below(400) == 0 {
                idle = random.below(40 * (t as u64 + 1));
            }
            // Mostly the innermost calls change, and sometimes much more.
            let pops = match random.below(100) {
                0 => stack.len(),
                1..10 => random.below(20) as usize,
                _ => random.below(4) as usize,
            };
            stack.truncate(stack.len().saturating_sub(pops).max(1));
            for _ in 0..=random.below(5) {
                if stack.len() >= MAX_DEPTH {
                    break;
                }
                let (prefix, func): (_, FuncId) = match stack.last() {
                    None => (None, t as FuncId % FUNCS),
                    Some(&prefix) => {
                        let caller = profile.stacks.get(prefix).item;
                        // Each function calls only a few others.
                        (Some(prefix), (caller * 7 + 1 + random.below(3) as u32) % FUNCS)
                    }
                };
                stack.push(profile.stacks.intern(prefix, func));
            }
            thread.stacks.push(stack.last().copied());
        }
        profile.threads.push(thread);
    }
    profile
}
