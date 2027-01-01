//! What the browser takes from the computer: all of its processes, also those of the web engine, which
//! the system lists under other names. Read when somebody looks at the page, never by itself.

use serde::Serialize;

/// What a process is there for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// This program.
    Own,
    /// Websites, our pages and the bar of the window.
    Pages,
    Extensions,
    Graphics,
    /// The rest of the engine: the network, the sound, the storage and what holds it together.
    Services,
}

/// The order on the screen.
const KINDS: [Kind; 5] = [Kind::Own, Kind::Pages, Kind::Extensions, Kind::Graphics, Kind::Services];

/// One process, in MB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Process {
    pub kind: Kind,
    /// In memory now, without counting twice what several processes share.
    pub ram: f32,
    /// With what the system has moved out of memory since, where it tells.
    pub reserved: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    pub kind: Kind,
    pub count: usize,
    pub ram: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Consumption {
    pub processes: usize,
    pub ram: f32,
    /// Only when each process has told it: a part of the sum would look like all of it.
    pub reserved: Option<f32>,
    pub parts: Vec<Part>,
}

pub fn sum(all: &[Process]) -> Consumption {
    let parts = KINDS.into_iter().filter_map(|kind| {
        let of_kind = || all.iter().filter(|process| process.kind == kind);
        let count = of_kind().count();
        (count > 0).then(|| Part { kind, count, ram: of_kind().map(|process| process.ram).sum() })
    });
    Consumption {
        processes: all.len(),
        ram: all.iter().map(|process| process.ram).sum(),
        reserved: all.iter().map(|process| process.reserved).sum(),
        parts: parts.collect(),
    }
}

/// The processes that hang under `roots`, with them: `(process, parent)`. A process can name a parent that
/// ended long ago and whose number is in use again: `ours` says by name which ones can be.
pub fn tree<T: Copy>(all: &[(u32, u32, T)], roots: &[u32], ours: impl Fn(&T) -> bool) -> Vec<(u32, T)> {
    let mut found: Vec<(u32, T)> = all.iter().filter(|(id, _, what)| roots.contains(id) && ours(what)).map(|p| (p.0, p.2)).collect();
    let mut next = 0;
    let mut parents = roots.to_vec();
    while next < parents.len() {
        let parent = parents[next];
        next += 1;
        for &(id, _, what) in all.iter().filter(|(_, of, what)| *of == parent && ours(what)) {
            if !parents.contains(&id) {
                parents.push(id);
                found.push((id, what));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_counted_once() {
        let process = |kind, ram, reserved| Process { kind, ram, reserved };
        let all = [
            process(Kind::Graphics, 40.0, Some(60.0)),
            process(Kind::Pages, 100.0, Some(150.0)),
            process(Kind::Own, 7.0, Some(20.0)),
            process(Kind::Pages, 50.0, Some(70.0)),
        ];
        let seen = sum(&all);
        assert_eq!((seen.processes, seen.ram, seen.reserved), (4, 197.0, Some(300.0)));
        assert_eq!(seen.parts, [
            Part { kind: Kind::Own, count: 1, ram: 7.0 },
            Part { kind: Kind::Pages, count: 2, ram: 150.0 },
            Part { kind: Kind::Graphics, count: 1, ram: 40.0 },
        ]);
        assert_eq!(sum(&[all[0], process(Kind::Pages, 1.0, None)]).reserved, None, "a part is not the sum");
    }

    #[test]
    fn the_tree_has_the_engine_and_nothing_else() {
        // 10 is ours. 11 is the engine of a normal window, 20 the one of a private window that Windows
        // started through the Explorer (5). 40 is a program that a link opened, 60 names a parent that is gone.
        let all = [
            (5, 1, "explorer"), (10, 5, "own"), (11, 10, "web"), (12, 11, "web"), (13, 12, "web"), (20, 5, "web"),
            (21, 20, "web"), (40, 10, "mail"), (41, 40, "web"), (60, 99, "web"), (70, 70, "web"),
        ];
        let mut found: Vec<u32> = tree(&all, &[10, 20], |name| *name == "web").into_iter().map(|p| p.0).collect();
        found.sort_unstable();
        assert_eq!(found, [11, 12, 13, 20, 21]);
    }
}
