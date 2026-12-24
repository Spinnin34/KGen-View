//! Movement of the reader. Every frame moves by the time since the one before it.

use std::time::{Duration, Instant};

use super::input::Hit;
use crate::ui::pdf::Button;

/// Time that something takes to change its place or size.
pub(super) const MOVE_TIME: Duration = Duration::from_millis(220);
/// How fast a spring closes the distance. It keeps its speed when the target changes.
const PULL: f64 = 17.0;

/// Fast at first and slow at the end, from 0 to 1.
pub(super) fn ease(since: Instant, time: Duration) -> f32 {
    let left = 1.0 - (since.elapsed().as_secs_f32() / time.as_secs_f32()).min(1.0);
    1.0 - left * left * left
}

/// A position that goes to another without jumps in its speed and without passing it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Spring {
    pub at: f64,
    pub to: f64,
    speed: f64,
}

impl Spring {
    pub fn new(at: f64, to: f64) -> Self {
        Self { at, to, speed: 0.0 }
    }

    /// Returns whether it is still moving.
    pub fn step(&mut self, seconds: f64) -> bool {
        let distance = self.at - self.to;
        let push = self.speed + PULL * distance;
        let fall = (-PULL * seconds).exp();
        self.at = self.to + (distance + push * seconds) * fall;
        self.speed = (self.speed - PULL * push * seconds) * fall;
        let moving = (self.at - self.to).abs() > 0.4 || self.speed.abs() > 12.0;
        if !moving {
            (self.at, self.speed) = (self.to, 0.0);
        }
        moving
    }
}

/// Something that appears and goes away little by little.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Part {
    Hover(Hit),
    Active(Button),
    Side,
    Find,
    Floating,
    Selection,
    Hint,
    Marker,
    Night,
}

pub(super) struct Motion {
    /// Windows can turn the animations off.
    pub enabled: bool,
    /// Something needs another frame.
    pub moving: bool,
    last: Option<Instant>,
    /// Length of this frame.
    pub seconds: f64,
    levels: Vec<(Part, f32)>,
}

impl Motion {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            moving: false,
            last: None,
            seconds: 0.0,
            levels: Vec::new(),
        }
    }

    /// Starts a frame and returns its length.
    pub fn begin_frame(&mut self) -> f64 {
        let now = Instant::now();
        let since = self
            .last
            .replace(now)
            .map_or(1.0, |last| (now - last).as_secs_f64());
        // After a pause the movement starts with a normal frame.
        self.levels.retain(|(_, level)| *level > 0.0);
        self.seconds = if !self.enabled {
            10.0
        } else if since > 0.1 {
            1.0 / 60.0
        } else {
            since
        };
        self.moving = false;
        self.seconds
    }

    /// Shows or hides something. Returns how much of it can be seen.
    pub fn level(&mut self, part: Part, visible: bool) -> f32 {
        let target = if visible { 1.0 } else { 0.0 };
        let follow = 1.0 - (-self.seconds * 20.0).exp() as f32;
        let index = self
            .levels
            .iter()
            .position(|(known, _)| *known == part)
            .unwrap_or(self.levels.len());
        if index == self.levels.len() {
            self.levels.push((part, 0.0));
        }
        let level = &mut self.levels[index].1;
        *level += (target - *level) * follow;
        if (target - *level).abs() < 0.01 {
            *level = target;
        } else {
            self.moving = true;
        }
        *level
    }
}

#[test]
fn springs_arrive_without_passing_their_place() {
    for frame in [1.0 / 240.0, 1.0 / 60.0, 1.0 / 20.0, 10.0] {
        let mut spring = Spring::new(0.0, 900.0);
        let (mut steps, mut last) = (0, 0.0);
        while spring.step(frame) {
            assert!(spring.at >= last && spring.at <= 900.0);
            last = spring.at;
            steps += 1;
            assert!(f64::from(steps) * frame < 1.2, "{frame}");
        }
        assert_eq!(spring.at, 900.0);
    }
    // A new target does not stop it.
    let mut spring = Spring::new(0.0, 100.0);
    for _ in 0..5 {
        spring.step(1.0 / 60.0);
    }
    let before = spring.at;
    spring.to = 300.0;
    spring.step(1.0 / 60.0);
    assert!(spring.at - before > 3.0);
}

#[test]
fn levels_change_little_by_little_and_stop() {
    let mut motion = Motion::new(true);
    motion.begin_frame();
    assert_eq!(motion.level(Part::Hint, false), 0.0);
    assert!(!motion.moving);
    let first = motion.level(Part::Find, true);
    assert!(first > 0.0 && first < 1.0 && motion.moving);
    let mut still = Motion::new(false);
    still.begin_frame();
    assert_eq!(still.level(Part::Find, true), 1.0);
    assert!(!still.moving);
}
