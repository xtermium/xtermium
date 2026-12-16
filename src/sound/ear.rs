//! How loud a sound's bass, middle and treble are right now, and where its beat falls (sound.rs).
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
    beat: Beat,
}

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
            beat: Beat::default(),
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
        if let Some(strength) = self.beat.step(sudden) {
            self.out[3] = strength;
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

/// Finds the beat and says it as it falls, not after: the tempo is how long it takes for what's
/// sudden to come again, a running score says where the beats have been (Ellis, "Beat Tracking by
/// Dynamic Programming", 2007), and half a beat after each the next one's place is worked out from it
/// (as Stark's BTrack does). In steps of a hundredth of a second.
struct Beat {
    sudden: Vec<f32>,
    score: Vec<f32>,
    /// Steps from a beat to the next, and how much the score of a beat that long ago counts.
    period: f32,
    weights: Vec<f32>,
    /// How well what's sudden repeats at that tempo: speech and noise don't.
    sure: f32,
    /// Steps until the next beat, and until it's time to say where the one after is.
    next: i32,
    ask: i32,
    /// Steps since the last beat, how many times in a row it looked like the off-beat, and whether
    /// it has gone over to the other side since: then a beat comes first, or it might never.
    gone: u32,
    doubt: u32,
    over: bool,
    /// The beat that's said, as one taps along to a song: a clock with a steady pace of its own (steps
    /// from a beat to the next, 0 before there's one) and how long ago its last beat was. What's heard
    /// only nudges it, unless another beat has been clearly the stronger one for a while.
    pace: f32,
    ago: f32,
    against: u32,
    /// How many beats it has been right for.
    proven: u32,
    /// How hard its beats are struck as a rule: what's much weaker, a quiet part, moves nothing.
    usual: f32,
    /// How hard each beat of four has been lately, and which of them the last one was.
    hard: [f32; 4],
    which: usize,
    /// Steps since anything was heard, and since the music began.
    still: u32,
    since: u32,
    /// Before there's a clock: the hardest hit lately, and steps since the last one said.
    hardest: f32,
    hit: u32,
}

impl Default for Beat {
    fn default() -> Beat {
        let mut b = Beat { sudden: vec![], score: vec![], period: 50.0, weights: vec![], sure: 0.0, next: 25, ask: 0, gone: 0, doubt: 0, over: false, pace: 0.0, ago: 0.0, against: 0, proven: 0, usual: 0.0, hard: [0.0; 4], which: 0, still: 0, since: 0, hardest: 0.0, hit: 0 };
        b.weigh();
        b
    }
}

/// When hits count before there's a clock: steps after the music began, from and to; how sudden at least,
/// and against the hardest lately; and how many steps apart.
const SETTLE: u32 = 30;
const FILL: u32 = 900;
const HARD: f32 = 0.25;
const SHARE: f32 = 0.6;
const APART: u32 = 38;

/// How many steps before a beat it's said: the page swells up to it (ui/lib/sound.svelte.ts).
const LEAD: i32 = 4;

impl Beat {
    fn weigh(&mut self) {
        let from = (self.period / 2.0).round() as usize;
        self.weights = (from..=(2.0 * self.period) as usize).map(|v| (-0.5 * (8.0 * (v as f32 / self.period).ln()).powi(2)).exp()).collect();
    }

    /// The best score a beat before step `at` gives it. `ahead`: scores after the last one known.
    fn best(&self, at: usize, ahead: &[f32]) -> f32 {
        let (from, known) = ((self.period / 2.0).round() as usize, self.score.len());
        let scores = self.weights.iter().enumerate().map_while(|(i, w)| {
            let j = at.checked_sub(from + i)?;
            Some(w * if j < known { self.score[j] } else { ahead[j - known] })
        });
        scores.fold(0.0, f32::max)
    }

    /// One step on. How strong a beat is, when one falls now.
    fn step(&mut self, sudden: f32) -> Option<f32> {
        if self.sudden.len() >= 2000 {
            self.sudden.drain(..1000);
            self.score.drain(..1000);
        }
        let best = self.best(self.score.len(), &[]);
        self.sudden.push(sudden);
        self.score.push(0.15 * sudden + 0.85 * best);
        self.still = if sudden > 0.01 { 0 } else { self.still + 1 };
        self.gone += 1;
        if self.sudden.len() > 150 && self.sudden.len().is_multiple_of(25) {
            self.tempo();
            self.side();
        }
        self.ask -= 1;
        if self.ask == 0 {
            self.next = self.foresee();
        }
        self.next -= 1;
        if self.next <= 0 {
            (self.next, self.ask) = (i32::MAX, (self.period / 2.0).round() as i32);
            (self.gone, self.over) = (0, false);
            self.heed();
        }
        self.hit += 1;
        self.tap().or_else(|| self.strike(sudden))
    }

    /// The tempo takes some seconds to find, and until it's there nothing would move: for the first
    /// ones of a song the hardest hits are its beat, as they fall.
    fn strike(&mut self, sudden: f32) -> Option<f32> {
        self.since = if self.still > 300 { 0 } else { self.since + 1 };
        // Its very first sound is sudden whatever it is, and may be all there is (a chime).
        if self.pace > 0.0 || !(SETTLE..FILL).contains(&self.since) {
            return None;
        }
        self.hardest = sudden.max(self.hardest * 0.998);
        let hard = sudden > HARD && sudden >= SHARE * self.hardest && self.hit > APART;
        hard.then(|| {
            self.hit = 0;
            0.8
        })
    }

    /// How hard the beats of the last eight seconds were struck, had they been `pace` steps apart and
    /// the last one `ago`.
    fn struck(&self, pace: f32, ago: f32) -> f32 {
        let last = self.sudden.len() - 1;
        let hits: Vec<f32> = (0..(800.0 / pace) as usize).map_while(|k| last.checked_sub((ago + k as f32 * pace).round() as usize)).map(|c| self.sudden[c.saturating_sub(2)..=(c + 2).min(last)].iter().fold(0.0, |a: f32, b| a.max(*b))).collect();
        hits.iter().sum::<f32>() / hits.len().max(1) as f32
    }

    /// A beat was heard now: the clock goes by it, or doesn't.
    fn heed(&mut self) {
        let here = self.struck(self.period, 0.0);
        if self.pace > 0.0 {
            let off = (self.ago + self.pace / 2.0).rem_euclid(self.pace) - self.pace / 2.0;
            if off.abs() < 0.15 * self.pace && (self.period / self.pace - 1.0).abs() < 0.05 {
                // The same beat: a little nearer to it, and to its pace, the less the longer it has been
                // right. Not in a quiet part: stray sounds near the beat would drag it along.
                if here > 0.7 * self.usual {
                    self.ago -= 0.2 * off;
                    self.pace += 0.03 * off + (1.0 / (self.proven + 2) as f32).max(0.02) * (self.period - self.pace);
                }
                self.usual += 0.1 * (here - self.usual);
                self.against = 0;
                self.proven += 1;
                return;
            }
            // Another one: easily believed at first, later only when it's clearly the stronger.
            let more = self.sure > 0.2 && here > (if self.proven < 16 { 1.0 } else { 1.2 }) * self.struck(self.pace, self.ago.rem_euclid(self.pace)) && here > 0.5 * self.usual;
            self.against = if more { self.against + 1 } else { self.against.saturating_sub(1) };
            self.usual *= 0.98;
            if self.against < if self.proven < 16 { 2 } else { 4 } {
                return;
            }
        } else if self.sure <= 0.2 {
            return;
        }
        (self.pace, self.ago, self.usual, self.against, self.proven) = (self.period, 0.0, here, 0, 0);
    }

    /// One step of the clock: how strong its beat is, when it's time to say one.
    fn tap(&mut self) -> Option<f32> {
        if self.still > 300 {
            // The music is over: the next song has a beat of its own.
            self.pace = 0.0;
        }
        if self.pace == 0.0 {
            return None;
        }
        let (was, lead) = (self.ago, self.pace - LEAD as f32);
        self.ago += 1.0;
        let say = was < lead && self.ago >= lead;
        if self.ago >= self.pace {
            self.ago -= self.pace;
            self.which = (self.which + 1) % 4;
        }
        if was < 6.0 && self.ago >= 6.0 {
            let end = self.sudden.len();
            let hard = self.sudden[end.saturating_sub(11)..end].iter().fold(0.0, |a: f32, b| a.max(*b));
            self.hard[self.which] += 0.5 * (hard - self.hard[self.which]);
        }
        // The main ones in full, the others as much less as they're weaker; nothing while it's silent.
        let most = self.hard.iter().fold(self.usual.max(0.01), |a: f32, b| a.max(*b));
        // Not right after a hit that was said before there was a clock.
        (say && self.still < 80 && self.hit as f32 > 0.4 * self.pace).then(|| 0.3 + 0.7 * self.hard[(self.which + 1) % 4] / most)
    }

    /// The tempo of the last six seconds, 67 to 160 beats a minute: the one at whose one, two, three
    /// and four beats back it's most alike. Those near 120 are likelier, and the
    /// one it had.
    fn tempo(&mut self) {
        let last = &self.sudden[self.sudden.len().saturating_sub(600)..];
        let mean = last.iter().sum::<f32>() / last.len() as f32;
        let alike = |v: usize| if v < last.len() { last[v..].iter().zip(last).map(|(a, b)| (a - mean) * (b - mean)).sum::<f32>() / (last.len() - v) as f32 } else { 0.0 };
        let all: Vec<f32> = (0..=362).map(|v| alike(v).max(0.0)).collect();
        let bell = |x: f32, wide: f32| (-0.5 * (x / wide).powi(2)).exp();
        let (mut most, mut found, mut sure) = (0.0, self.period, 0.0);
        for q in (150..=360).map(|q| q as f32 / 4.0) {
            let at = |v: f32| all[v as usize] * (1.0 - v.fract()) + all[v as usize + 1] * v.fract();
            let back = [1.0, 2.0, 3.0, 4.0].map(|k| at(q * k));
            let (sum, least) = (back.iter().sum::<f32>(), back.iter().fold(f32::MAX, |a, b| a.min(*b)));
            // All four alike, and half a beat back too: at two thirds of the tempo only every other one
            // is, and a beat is split in two far more often than in three.
            let even = (4.0 * least / sum.max(1e-9)).sqrt() * (1.0 + 4.0 * at(q / 2.0) / sum.max(1e-9));
            let much = sum * even * bell((q / 50.0).ln(), 0.4) * (1.0 + 0.2 * bell((q / self.period).ln(), 0.06));
            if much > most {
                (most, found, sure) = (much, q, sum / (4.0 * all[0].max(1e-9)));
            }
        }
        (self.period, self.sure) = (found, sure);
        self.weigh();
    }

    /// Is it on the beats, or between them? What's been sudden at either over the last ten says; when
    /// it's the other side twice running, over to that.
    fn side(&mut self) {
        if self.over {
            return;
        }
        let (last, period) = (self.sudden.len() - 1, self.period);
        let at = |back: f32| -> f32 {
            (0..10).filter_map(|k| last.checked_sub((back + k as f32 * period).round() as usize)).map(|c| self.sudden[c.saturating_sub(2)..=(c + 2).min(last)].iter().fold(0.0, |a: f32, b| a.max(*b))).sum()
        };
        let here = self.gone as f32 % period;
        let (there, most) = (2..(period + 2.0) as usize).map(|f| (f as f32, at(f as f32))).fold((here, 0.0), |a, b| if b.1 > a.1 { b } else { a });
        let off = ((there - here) % period + 1.5 * period) % period - period / 2.0;
        if off.abs() <= 0.2 * period || most <= 1.1 * at(if here < 2.0 { here + period } else { here }) {
            self.doubt = 0;
            return;
        }
        self.doubt += 1;
        if self.doubt > 1 {
            let next = period - there;
            (self.doubt, self.ask, self.over) = (0, 0, true);
            self.next = if next < 0.3 * period { next + period } else { next }.round() as i32;
        }
    }

    /// How many steps away the next beat is, most likely: where the score goes on highest, around
    /// half a beat from now.
    fn foresee(&self) -> i32 {
        let (mut ahead, mut most, mut at) = (vec![], -1.0, self.period / 2.0);
        for i in 0..(self.period * 1.5) as usize {
            let score = self.best(self.score.len() + i, &ahead);
            ahead.push(score);
            let away = i as f32 + 1.0;
            let much = score * (-0.5 * ((away - self.period / 2.0) / (self.period / 4.0)).powi(2)).exp();
            if much > most {
                (most, at) = (much, away);
            }
        }
        at as i32
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    /// The beats said in a song, for looking at: SONG=<16-bit mono at 48 kHz> cargo test a_song -- --ignored --nocapture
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
                    let beat = ear.levels()[3];
                    if beat > was {
                        println!("BEAT {:.3} {:.2} {:.1} {:.2}", i as f32 / 48000.0 + super::LEAD as f32 / 100.0, beat, 6000.0 / ear.beat.pace, ear.beat.sure);
                    }
                    was = beat;
                }
            }
        }
    }

    /// A song with a quiet break, nothing in it but knocks beside the beat: it goes on counting, and is
    /// on the beat when the drums are back.
    #[test]
    fn a_break_is_counted_through() {
        for bpm in [89.0, 100.0, 128.0] {
            let (mut ear, mut was, every) = (super::Ear::new(48000.0), 0.0, 60.0 / bpm);
            let (from, to) = ((16.0f32 / every).round() * every, (24.0f32 / every).round() * every);
            let (mut good, mut all) = (0, 0);
            for i in 0..48000 * 32 {
                let t = i as f32 / 48000.0;
                let (k, quiet) = (t % every, t >= from && t < to);
                let kick = (TAU * (52.0 * k + 3.0 * (1.0 - (-k * 40.0).exp()))).sin() * (-k * 9.0).exp();
                let snare = if (t / every) as i32 % 2 == 1 { 0.5 * (TAU * 1800.0 * t).sin() * (-k * 18.0).exp() } else { 0.0 };
                let knock = (t * 1.7).fract() / 1.7;
                let stray = 0.15 * (TAU * 400.0 * t).sin() * (-knock * 20.0).exp();
                ear.hear(0.5 * if quiet { stray } else { kick + snare });
                if i % 768 == 767 {
                    let beat = ear.levels()[3];
                    if beat > was && t > 8.0 {
                        let off = (t + super::LEAD as f32 / 100.0 + every / 2.0) % every - every / 2.0;
                        (good, all) = (good + (off.abs() < 0.05) as i32, all + 1);
                    }
                    was = beat;
                }
            }
            assert!(good as f32 > 0.95 * all as f32 && (all as f32 * every / 24.0 - 1.0).abs() < 0.08, "{bpm} a minute: {good} of {all} right");
        }
    }

    /// Songs pressed flat, loud and quiet: a kick on every beat, a snare, a chord, and between the beats
    /// what would lead it astray, bass and hats. Once it has listened for a few seconds every beat it says falls
    /// on one of the song's, within what an eye can tell, and it says them all. Silence is nothing.
    #[test]
    fn a_beat_is_heard() {
        for (bpm, held, gain) in [(128.0, true, 0.5), (120.0, false, 0.5), (120.0, true, 0.01), (100.0, false, 0.5), (128.0, false, 0.01), (150.0, false, 0.5), (150.0, false, 0.01), (84.0, false, 0.5), (117.0, false, 0.5), (140.0, false, 0.5), (140.0, true, 0.5)] {
            let mut ear = super::Ear::new(48000.0);
            // Nothing plays at first.
            (0..48000 * 5).for_each(|_| ear.hear(0.0));
            let (mut beats, mut was, every) = (Vec::new(), 0.0, 60.0 / bpm);
            for i in 0..48000 * 24 {
                let t = i as f32 / 48000.0;
                let (k, h) = (t % every, t % (every / 2.0));
                let noise = (i as u32).wrapping_mul(2654435769).rotate_left(13).wrapping_mul(1640531527) as f32 / 2f32.powi(31) - 1.0;
                let kick = (TAU * (52.0 * k + 3.0 * (1.0 - (-k * 40.0).exp()))).sin() * (-k * 9.0).exp();
                // The bass between the beats, or held, is louder than on them, with an open hat.
                let between = if k >= every / 2.0 { 1.0 } else { 0.3 };
                let bass = 0.6 * ((TAU * 55.0 * t).sin() + 0.35 * (TAU * 110.0 * t).sin()) * if held { 0.7 } else { between * (-h * 5.0).exp() };
                let click = 0.25 * noise * (-k * 200.0).exp();
                let chord = 0.12 * ((TAU * 220.0 * t).sin() + (TAU * 277.2 * t).sin());
                let snare = if !held && (t / every) as i32 % 2 == 1 { 0.6 * noise * (-k * 18.0).exp() } else { 0.0 };
                ear.hear(gain * ((kick + click + bass + chord + snare + 0.3 * between * noise * (-h * 20.0).exp()) * 2.0).tanh());
                if i % 768 == 767 {
                    let beat = ear.levels()[3];
                    if beat > was && t > 8.0 {
                        beats.push(t + super::LEAD as f32 / 100.0);
                    }
                    was = beat;
                }
            }
            let off = |t: f32| (t + every / 2.0) % every - every / 2.0;
            let good = beats.iter().filter(|t| off(**t).abs() < 0.045).count();
            let summary = format!("{bpm} a minute at {gain}: {} beats, {good} of them right, {:.0} ms off on average, {:.0} in the song", beats.len(), 1000.0 * beats.iter().map(|t| off(*t)).sum::<f32>() / beats.len() as f32, 16.0 / every);
            println!("{summary}");
            assert!(good as f32 > 0.95 * beats.len() as f32 && (beats.len() as f32 * every / 16.0 - 1.0).abs() < 0.08, "{summary}");
        }
        let mut ear = super::Ear::new(48000.0);
        (0..96000).for_each(|_| ear.hear(0.0));
        assert_eq!(ear.levels(), [0.0; 4]);
    }
}
