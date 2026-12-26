use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    Pipelines,
    MakingTextures,
    Textures,
    Card,
    Reflex,
    Screen,
}

const NAMES: [&str; 6] = [
    "waiting for pipelines",
    "making textures",
    "waiting for textures",
    "waiting for the card",
    "Reflex's sleep",
    "handing the picture over",
];
const KINDS: usize = NAMES.len();

const WINDOW: usize = 60;
const FELT_US: u32 = 50_000;
const LITTLE_US: u32 = 300;
const LINES_A_SECOND: u32 = 3;

static LONGEST_US: [AtomicU32; KINDS] = [const { AtomicU32::new(0) }; KINDS];
static TIMES: [AtomicU32; KINDS] = [const { AtomicU32::new(0) }; KINDS];

#[inline]
pub fn spent(on: On, us: u64) {
    if us == 0 {
        return;
    }
    LONGEST_US[on as usize].fetch_max(us.min(u64::from(u32::MAX)) as u32, Relaxed);
    TIMES[on as usize].fetch_add(1, Relaxed);
}

pub struct Timer(On, Instant);

impl Timer {
    #[inline]
    pub fn start(on: On) -> Self {
        Self(on, Instant::now())
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        spent(self.0, self.1.elapsed().as_micros() as u64);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    took_us: u32,
    longest_us: [u32; KINDS],
    times: [u32; KINDS],
}

impl Frame {
    const NONE: Self = Self { took_us: 0, longest_us: [0; KINDS], times: [0; KINDS] };

    pub fn over(took_us: u32) -> Self {
        Self {
            took_us,
            longest_us: LONGEST_US.each_ref().map(|n| n.swap(0, Relaxed)),
            times: TIMES.each_ref().map(|n| n.swap(0, Relaxed)),
        }
    }
}

fn is_long(took_us: u32, usual_us: u32) -> bool {
    took_us > (usual_us / 2 * 3).max(usual_us + 6_000)
}

pub struct Slow {
    last: [Frame; WINDOW],
    seen: usize,
    second_us: u32,
    told: u32,
    untold: u32,
}

impl Default for Slow {
    fn default() -> Self {
        Self { last: [Frame::NONE; WINDOW], seen: 0, second_us: 0, told: 0, untold: 0 }
    }
}

impl Slow {
    pub fn frame(&mut self, number: u64, frame: Frame, in_world: bool) -> Option<String> {
        self.second_us = self.second_us.saturating_add(frame.took_us);
        if self.second_us >= 1_000_000 {
            (self.second_us, self.told) = (0, 0);
        }
        let usual = if in_world && frame.took_us > FELT_US { self.usual() } else { None };
        self.last[self.seen % WINDOW] = frame;
        self.seen += 1;
        let usual = usual.filter(|usual| is_long(frame.took_us, usual.took_us))?;
        if self.told == LINES_A_SECOND {
            self.untold += 1;
            return None;
        }
        self.told += 1;
        let mut line = went_to(number, &frame, &usual);
        match std::mem::take(&mut self.untold) {
            0 => {}
            more => {
                let _ = write!(line, "; {more} more before it had no line");
            }
        }
        Some(line)
    }

    fn usual(&self) -> Option<Frame> {
        let known = self.seen.min(WINDOW);
        if known < WINDOW / 2 {
            return None;
        }
        let middle = |of: &dyn Fn(&Frame) -> u32| {
            let mut all = self.last.map(|f| of(&f));
            *all[..known].select_nth_unstable(known / 2).1
        };
        Some(Frame {
            took_us: middle(&|f| f.took_us),
            longest_us: std::array::from_fn(|kind| middle(&|f| f.longest_us[kind])),
            times: [0; KINDS],
        })
    }
}

fn went_to(number: u64, frame: &Frame, usual: &Frame) -> String {
    let beyond = |kind: usize| frame.longest_us[kind].saturating_sub(usual.longest_us[kind]);
    let mut kinds: [usize; KINDS] = std::array::from_fn(|kind| kind);
    kinds.sort_by_key(|&kind| std::cmp::Reverse((beyond(kind), frame.longest_us[kind])));
    let left = frame.took_us.saturating_sub(usual.took_us).saturating_sub(beyond(kinds[0]));
    let mut line = format!(
        "long frame {number}: {:.1} ms, usual {:.1}; the longest of each kind:",
        ms(frame.took_us),
        ms(usual.took_us)
    );
    for kind in kinds.into_iter().filter(|&kind| frame.longest_us[kind] >= LITTLE_US) {
        let _ = write!(line, " {} {:.1} ms ({}", NAMES[kind], ms(frame.longest_us[kind]), frame.times[kind]);
        if usual.longest_us[kind] >= LITTLE_US {
            let _ = write!(line, ", usual {:.1}", ms(usual.longest_us[kind]));
        }
        line.push_str("),");
    }
    let _ = write!(line, " unexplained {:.1} ms", ms(left));
    line
}

fn ms(us: u32) -> f64 {
    f64::from(us) / 1e3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(took_ms: u32, held: &[(On, u32, u32)]) -> Frame {
        let mut frame = Frame { took_us: took_ms * 1000, ..Frame::NONE };
        for &(on, us, times) in held {
            frame.longest_us[on as usize] = us;
            frame.times[on as usize] = times;
        }
        frame
    }

    fn after(frames: usize, usual: Frame) -> Slow {
        let mut slow = Slow::default();
        for number in 0..frames {
            assert_eq!(slow.frame(number as u64, usual, true), None);
        }
        slow
    }

    #[test]
    fn a_frame_is_long_by_half_as_much_again_and_by_six_milliseconds_at_least() {
        assert!(!is_long(50_000, 33_400) && is_long(50_200, 33_400));
        assert!(!is_long(10_900, 5_000) && is_long(11_100, 5_000));
    }

    #[test]
    fn a_long_frame_is_told_of_only_when_felt_in_the_world_and_the_usual_is_known() {
        let (usual, long) = (frame(33, &[]), frame(51, &[]));
        assert!(after(60, usual).frame(61, long, true).is_some());
        assert_eq!(after(29, usual).frame(30, long, true), None);
        assert!(after(30, usual).frame(31, long, true).is_some());
        assert_eq!(after(60, usual).frame(61, long, false), None);
        assert_eq!(after(60, frame(16, &[])).frame(61, frame(45, &[]), true), None);
        assert_eq!(after(60, frame(45, &[])).frame(61, long, true), None);
    }

    #[test]
    fn the_usual_is_that_of_the_last_frames_and_a_few_long_ones_do_not_move_it() {
        let mut slow = after(60, frame(33, &[]));
        for number in 0..20 {
            slow.frame(number, frame(90, &[]), true);
        }
        assert_eq!(slow.usual().unwrap().took_us, 33_000);
        for number in 0..40 {
            slow.frame(number, frame(40, &[]), true);
        }
        assert_eq!(slow.usual().unwrap().took_us, 40_000);
    }

    #[test]
    fn what_went_beyond_its_own_usual_comes_first_and_the_rest_is_unexplained() {
        let mut slow = after(60, frame(33, &[(On::Reflex, 15_000, 1), (On::Card, 2_000, 3), (On::Screen, 100, 1)]));
        let line = slow
            .frame(
                27220,
                frame(60, &[(On::Reflex, 15_000, 1), (On::Card, 12_000, 4), (On::MakingTextures, 6_500, 9), (On::Screen, 200, 1)]),
                true,
            )
            .unwrap();
        assert_eq!(
            line,
            "long frame 27220: 60.0 ms, usual 33.0; the longest of each kind: waiting for the card 12.0 ms (4, usual 2.0), \
             making textures 6.5 ms (9), Reflex's sleep 15.0 ms (1, usual 15.0), unexplained 17.0 ms"
        );
        let line = slow.frame(27221, frame(60, &[]), true).unwrap();
        assert_eq!(line, "long frame 27221: 60.0 ms, usual 33.0; the longest of each kind: unexplained 27.0 ms");
    }

    #[test]
    fn a_bad_second_has_a_few_lines_and_the_next_says_how_many_had_none() {
        let mut slow = after(60, frame(30, &[]));
        slow.second_us = 0;
        let told: Vec<bool> = (0..6).map(|n| slow.frame(n, frame(100, &[]), true).is_some()).collect();
        assert_eq!(told, [true, true, true, false, false, false]);
        for _ in 0..12 {
            assert_eq!(slow.frame(9, frame(30, &[]), true), None);
        }
        let line = slow.frame(10, frame(100, &[]), true).unwrap();
        assert!(line.ends_with("; 3 more before it had no line"), "{line}");
        assert!(!slow.frame(11, frame(100, &[]), true).unwrap().contains("had no line"));
    }

    #[test]
    fn a_frame_takes_the_longest_and_the_number_of_each_kind_and_leaves_none_behind() {
        spent(On::Pipelines, 4_000);
        spent(On::Pipelines, 9_000);
        spent(On::Pipelines, 0);
        drop(Timer(On::MakingTextures, Instant::now() - std::time::Duration::from_millis(5)));
        let one = Frame::over(33_000);
        assert_eq!((one.took_us, one.longest_us[0], one.times[0]), (33_000, 9_000, 2));
        assert!(one.longest_us[1] >= 5_000 && one.times[1] == 1);
        let next = Frame::over(33_000);
        assert_eq!((next.longest_us[0], next.times[0], next.times[1]), (0, 0, 0));
    }
}
