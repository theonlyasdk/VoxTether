use super::Settings;

// Both time effects run on interleaved frames. A logical clear makes a long
// tail unreachable immediately on mute or bypass, without zeroing megabytes.
#[derive(Default)]
struct Line {
    data: Vec<f32>,
    cursor: usize,
    filled: usize,
}

impl Line {
    fn prepare(&mut self, size: usize) {
        if self.data.len() != size {
            self.data.resize(size, 0.);
            self.clear();
        }
    }

    fn clear(&mut self) {
        self.cursor = 0;
        self.filled = 0;
    }

    #[inline]
    fn read(&self, distance: usize) -> f32 {
        if self.filled < distance {
            return 0.;
        }
        let cursor = if self.cursor < distance {
            self.cursor + self.data.len()
        } else {
            self.cursor
        };
        self.data[cursor - distance]
    }

    #[inline]
    fn push(&mut self, x: f32) {
        self.data[self.cursor] = x;
        self.filled = (self.filled + 1).min(self.data.len());
        self.cursor += 1;
        if self.cursor == self.data.len() {
            self.cursor = 0;
        }
    }
}

#[derive(Default)]
pub(super) struct Echo {
    line: Line,
    distance: usize,
}

impl Echo {
    pub fn clear(&mut self) {
        self.line.clear();
        self.distance = 0;
    }

    pub fn process(&mut self, samples: &mut [f32], channels: usize, rate: u32, s: &Settings) {
        self.line
            .prepare((rate as usize * 3).div_ceil(4) * channels);
        let distance = (rate as f32 * s.delay_ms / 1000.).round() as usize * channels;
        let previous = if self.distance == 0 {
            distance
        } else {
            self.distance
        };
        let frames = samples.len() / channels;
        for (i, frame) in samples.chunks_exact_mut(channels).enumerate() {
            let fade = (i + 1) as f32 / frames as f32;
            for x in frame {
                let mut wet = self.line.read(distance);
                if previous != distance {
                    let old = self.line.read(previous);
                    wet = old + (wet - old) * fade;
                }
                self.line.push(*x + wet * s.feedback);
                *x += (wet - *x) * s.delay_mix;
            }
        }
        self.distance = distance;
    }
}

#[derive(Default)]
pub(super) struct Room {
    lines: [Line; 4],
    damped: [[f32; 4]; 8],
}

impl Room {
    pub fn clear(&mut self) {
        for line in &mut self.lines {
            line.clear();
        }
        self.damped = [[0.; 4]; 8];
    }

    pub fn process(&mut self, samples: &mut [f32], channels: usize, rate: u32, s: &Settings) {
        // A four-line feedback delay network. The orthogonal reflection matrix
        // preserves energy, so each path can decay by 60 dB in decay_s seconds.
        let mut gains = [0.; 4];
        for (i, ms) in [23.3, 29.7, 37.1, 43.7].into_iter().enumerate() {
            let length = (rate as f32 * ms * 0.001).round() as usize;
            self.lines[i].prepare(length * channels);
            gains[i] = 0.001f32.powf(ms * 0.001 / s.decay_s);
        }
        for frame in samples.chunks_exact_mut(channels) {
            for (ch, x) in frame.iter_mut().enumerate() {
                let taps = &mut self.damped[ch];
                let mut sum = 0.;
                for (i, line) in self.lines.iter().enumerate() {
                    let delayed = line.read(line.data.len());
                    taps[i] = delayed + (taps[i] - delayed) * s.damping;
                    sum += taps[i];
                }
                for (i, line) in self.lines.iter_mut().enumerate() {
                    let next = *x * 0.5 + (taps[i] - sum * 0.5) * gains[i];
                    line.push(if next.abs() < 1e-20 { 0. } else { next });
                }
                let wet = (taps[0] - taps[1] + taps[2] - taps[3]) * 0.5;
                *x += (wet - *x) * s.reverb_mix;
            }
        }
    }
}
