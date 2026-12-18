//! How loud a sound's bass, middle and treble are right now, and when something in it hits (sound.rs).
use super::TICK;

/// What has been heard so far, boiled down.
pub struct Ear {
    /// How far each filter follows a sample: up to 150 Hz, and up to 3 kHz.
    follow: [f32; 2],
    low: [f32; 2],
    middle: f32,
    /// The bands since the last `levels`, and the loudest each has been lately: levels are measured
    /// against it, so a quiet song moves things as much as a loud one.
    sums: [f32; 3],
    count: u32,
    loudest: [f32; 3],
    out: [f32; 4],
    /// The same for the beat: the bands over a hundredth of a second, the last three times.
    step: [f32; 3],
    steps: u32,
    per_step: u32,
    top: [f32; 3],
    before: [[f32; 3]; 3],
    /// How small a hit still counts: 1 as made, more for more of them (Settings › Appearance, Sound).
    pub sense: f32,
    /// The hardest hit lately, and steps since the last one said.
    hardest: f32,
    since: u32,
}

/// A hit is said when it's this sudden at least, this much of the hardest lately, and this many
/// steps (hundredths of a second) after the last: at 1 the drums of a song, not every note in it.
const HARD: f32 = 0.2;
const SHARE: f32 = 0.5;
const APART: u32 = 10;

impl Ear {
    pub fn new(rate: f32) -> Ear {
        let follow = [150.0, 3000.0].map(|hz: f32| 1.0 - (-std::f32::consts::TAU * hz / rate).exp());
        Ear {
            follow,
            low: [0.0; 2],
            middle: 0.0,
            sums: [0.0; 3],
            count: 0,
            loudest: [0.0; 3],
            out: [0.0; 4],
            step: [0.0; 3],
            steps: 0,
            per_step: (rate / 100.0) as u32,
            top: [0.0; 3],
            before: [[0.0; 3]; 3],
            sense: 1.0,
            hardest: 0.0,
            since: 0,
        }
    }

    pub fn hear(&mut self, x: f32) {
        self.low[0] += self.follow[0] * (x - self.low[0]);
        self.low[1] += self.follow[0] * (self.low[0] - self.low[1]);
        self.middle += self.follow[1] * (x - self.middle);
        let bands = [self.low[1], self.middle - self.low[1], x - self.middle];
        for (sum, band) in self.sums.iter_mut().zip(bands) {
            *sum += band * band;
        }
        self.count += 1;
        for (sum, band) in self.step.iter_mut().zip(bands) {
            *sum += band * band;
        }
        self.steps += 1;
        if self.steps < self.per_step {
            return;
        }
        // How sudden it is: what wasn't there a moment ago, against the loudest of the last three
        // (a low note's own swing isn't a hit). Mostly by how loud it really is, or a bass note between
        // two beats counts as much as the drum on them; and the bass for less than the rest, as a
        // drum is in all three bands and a note in one.
        let (mut now, mut sudden) = ([0.0; 3], 0.0);
        for i in 0..3 {
            let loud = (self.step[i] / self.steps as f32).sqrt();
            self.top[i] = loud.max(self.top[i] * (-0.01f32 / 8.0).exp()).max(0.0005);
            now[i] = (1.0 + loud / self.top[i]).ln();
            sudden += [0.6, 1.0, 0.4][i] * (now[i] - self.before.iter().map(|b| b[i]).fold(0.0, f32::max)).max(0.0);
        }
        self.before.rotate_right(1);
        self.before[0] = now;
        (self.step, self.steps) = ([0.0; 3], 0);
        // Said as it falls, with nothing worked out first: no tempo to find, so the first hit of
        // a song moves things, and so does a knock, a voice or a song with no steady beat. The
        // hardest lately fades in a second or two, so a quiet part has hits of its own.
        self.since += 1;
        self.hardest = sudden.max(self.hardest * 0.995);
        // A dull ear still hears the hardest: its share is never all of it.
        if sudden * self.sense > HARD && sudden >= (SHARE / self.sense).min(0.9) * self.hardest && self.since >= APART {
            self.since = 0;
            self.out[3] = 0.3 + 0.7 * sudden / self.hardest;
        }
    }

    /// The levels now: up at once, down in a fifth of a second.
    pub fn levels(&mut self) -> [f32; 4] {
        let now = self.out[3];
        let fall = (-TICK / 0.18).exp();
        for i in 0..3 {
            let loud = (self.sums[i] / self.count.max(1) as f32).sqrt();
            // Below this it's silence, or noise: never blown up to full.
            self.loudest[i] = loud.max(self.loudest[i] * (-TICK / 8.0).exp()).max(0.0005);
            self.out[i] = (loud / self.loudest[i]).max(self.out[i] * fall);
        }
        (self.sums, self.count) = ([0.0; 3], 0);
        self.out[3] *= fall;
        [self.out[0], self.out[1], self.out[2], now]
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    /// The hits said in a song, for looking at: SONG=<16-bit mono at 48 kHz> cargo test a_song -- --ignored --nocapture
    #[test]
    #[ignore]
    fn a_song() {
        for name in std::env::var("SONG").unwrap().split(';') {
            println!("SONG {name}");
            let song = std::fs::read(name).unwrap();
            let (mut ear, mut was) = (super::Ear::new(48000.0), 0.0);
            for (i, x) in song.as_chunks::<2>().0.iter().enumerate() {
                ear.hear(i16::from_le_bytes(*x) as f32 / 32768.0);
                if i % 768 == 767 {
                    let hit = ear.levels()[3];
                    if hit > was {
                        println!("HIT {:.3} {:.2}", i as f32 / 48000.0, hit);
                    }
                    was = hit;
                }
            }
        }
    }

    /// When the hits of a song were said: a kick every half second, a soft hat between two, loud or
    /// quiet, heard at `sense`. From its very first sound on.
    fn hits(gain: f32, sense: f32) -> Vec<f32> {
        let mut ear = super::Ear::new(48000.0);
        ear.sense = sense;
        // Nothing plays at first.
        (0..48000 * 2).for_each(|_| ear.hear(0.0));
        let (mut said, mut was) = (Vec::new(), 0.0);
        for i in 0..48000 * 8 {
            let t = i as f32 / 48000.0;
            let (k, h) = (t % 0.5, (t + 0.25) % 0.5);
            let noise = (i as u32).wrapping_mul(2654435769).rotate_left(13).wrapping_mul(1640531527) as f32 / 2f32.powi(31) - 1.0;
            let kick = (TAU * (52.0 * k + 3.0 * (1.0 - (-k * 40.0).exp()))).sin() * (-k * 9.0).exp() + 0.5 * noise * (-k * 60.0).exp();
            let hat = 0.25 * noise * (-h * 60.0).exp();
            ear.hear(gain * (kick + hat));
            if i % 768 == 767 {
                let hit = ear.levels()[3];
                if hit > was {
                    said.push(t);
                }
                was = hit;
            }
        }
        said
    }

    /// Every kick is said as it falls, the first one too, loud or quiet; the hats only to a keener
    /// ear, and to a dull one still the kicks. Silence is nothing.
    #[test]
    fn hits_are_heard_at_once() {
        let near = |t: f32, to: f32| (t + 0.25 - to) % 0.5 - 0.25;
        for gain in [0.5, 0.01] {
            let said = hits(gain, 1.0);
            assert_eq!(said.len(), 16, "at {gain}: {said:?}");
            assert!(said[0] < 0.05 && said.iter().all(|t| (0.0..0.05).contains(&near(*t, 0.0))), "at {gain}: {said:?}");
        }
        let keen = hits(0.5, 4.0);
        assert!(keen.iter().filter(|t| near(**t, 0.25).abs() < 0.05).count() >= 14, "{keen:?}");
        let dull = hits(0.5, 0.25);
        assert!(dull.len() >= 14 && dull.iter().all(|t| near(*t, 0.0).abs() < 0.05), "{dull:?}");
        let mut ear = super::Ear::new(48000.0);
        (0..96000).for_each(|_| ear.hear(0.0));
        assert_eq!(ear.levels(), [0.0; 4]);
    }
}
