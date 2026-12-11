//! Synthesized sound effects: a fixed 32-voice software synth fed to an
//! AAudio output stream on Android (phase 3).
//!
//! This is a port of the mockup's WebAudio `tone()` / `noiseHit()` /
//! `keySound()` family (`~/workspace/android-build/app/src/main/assets/
//! index.html`). The rules carried over unchanged:
//!
//! * Master gain 0.5, applied once at mix-down.
//! * At most [`MAX_VOICES`] (32) simultaneous voices, tones and noise
//!   sharing the same pool. A new sound never stops an earlier one; when
//!   the pool is full the new sound is dropped silently.
//! * A tone is an oscillator with a 6 ms linear attack and an exponential
//!   decay to 0.0001 at the end of its duration. `freq_end` sweeps the
//!   frequency exponentially over the duration. Every tone gets a ±1%
//!   random detune, as in the mockup.
//! * The result pitch stage (0..=6, semitones `[0, 2, 4, 7, 9, 12, 14]`)
//!   multiplies the frequency of every tone. Noise is not pitched, also
//!   as in the mockup.
//! * Digit keys each have their own timbre (see [`AudioEngine::key_sound`]);
//!   pitch comes from calculation progress ([`progress_freq`]), never from
//!   typing speed.
//!
//! Allocation discipline: the voice pool is a fixed array inside a
//! `Mutex<Synth>`. Enqueueing a tone and rendering a buffer allocate
//! nothing. The AAudio data callback only `try_lock`s the synth (silence
//! if contended, which can only be the brief enqueue on the UI thread),
//! renders into the provided buffer, and cannot panic out of the callback.
//!
//! On non-Android targets everything except [`AudioEngine::start_android`]
//! works exactly the same, with [`AudioEngine::render`] as the output, so
//! the synth is unit-testable on the host.
//!
//! Integration (parent side): create one `AudioEngine`, call
//! `start_android()` once early (before the first sound; queued voices are
//! cleared when the stream (re)starts so nothing stale blasts out), mirror
//! the SOUND switch into `set_enabled`, mirror `CalcState::pitch_stage`
//! into `set_pitch_stage`, then call the `*_sound` helpers from the same
//! places the mockup calls its JS counterparts. All methods take `&self`.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Simultaneous voice cap, tones and noise combined (mockup value).
pub const MAX_VOICES: usize = 32;
/// Master gain applied at mix-down (mockup value).
pub const MASTER_GAIN: f32 = 0.5;

const ATTACK_SEC: f32 = 0.006;
const DEFAULT_SAMPLE_RATE: u32 = 48_000;
/// Band-pass centre / Q of the mockup's `noiseHit`.
const NOISE_CENTER_HZ: f32 = 1900.0;
const NOISE_Q: f32 = 0.7;
/// Result pitch-stage semitones, stage 0..=6.
const PITCH_SEMIS: [i32; 7] = [0, 2, 4, 7, 9, 12, 14];
/// Pentatonic semitones used by [`progress_freq`].
const PENTA: [i32; 5] = [0, 2, 4, 7, 9];

/// Oscillator waveform. `Noise` is white noise through the 1900 Hz
/// band-pass, i.e. the `noiseHit` voice; its `freq` in [`ToneSpec`] is the
/// band-pass centre (use 1900 for the mockup sound) and it ignores the
/// pitch stage and detune, like the mockup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wave {
    Sine,
    Triangle,
    Square,
    Sawtooth,
    Noise,
}

/// One tone request. `freq_end` sweeps exponentially from `freq` to that
/// value over `dur`; `delay` postpones the start. All times are seconds.
#[derive(Clone, Copy, Debug)]
pub struct ToneSpec {
    pub freq: f32,
    pub freq_end: Option<f32>,
    pub wave: Wave,
    pub dur: f32,
    pub vol: f32,
    pub delay: f32,
}

impl ToneSpec {
    pub fn new(freq: f32, wave: Wave, dur: f32, vol: f32) -> Self {
        ToneSpec {
            freq,
            freq_end: None,
            wave,
            dur,
            vol,
            delay: 0.0,
        }
    }

    pub fn with_freq_end(mut self, freq_end: f32) -> Self {
        self.freq_end = Some(freq_end);
        self
    }

    pub fn with_delay(mut self, delay: f32) -> Self {
        self.delay = delay;
        self
    }
}

/// Pitch multiplier for a result pitch stage (clamped to 0..=6).
pub fn pitch_multiplier(stage: u8) -> f32 {
    let semi = PITCH_SEMIS[(stage.min(6)) as usize];
    2f32.powf(semi as f32 / 12.0)
}

/// Mockup `progressFreq(level)`: pitch from calculation progress, capped
/// at one octave above 523.25 Hz. `level` 0 and 1 both give the base.
pub fn progress_freq(level: u32) -> f32 {
    let step = level.saturating_sub(1) as i32;
    let semi = ((step / 5) * 12 + PENTA[(step % 5) as usize]).min(12);
    523.25 * 2f32.powf(semi as f32 / 12.0)
}

/// One sounding (or delayed) voice. All per-sample coefficients are
/// precomputed at enqueue time so rendering is a handful of multiplies.
#[derive(Clone, Copy)]
struct Voice {
    wave: Wave,
    /// Oscillator phase in cycles, kept in [0, 1).
    phase: f32,
    /// Current frequency; multiplied by `freq_step` each sample.
    freq: f32,
    freq_step: f32,
    vol: f32,
    /// Current decay-phase gain (starts at `vol`).
    env: f32,
    decay_step: f32,
    attack_samples: u32,
    dur_samples: u32,
    /// Samples rendered since the (post-delay) start.
    pos: u32,
    delay_samples: u32,
    /// Wall-clock expiry, only used to prune voices that never got
    /// rendered (stream not started / disconnected) so the pool cannot
    /// stay full of ghosts. Never read in the render path.
    deadline: Instant,
    // Noise voice state: xorshift RNG + RBJ band-pass (b1 = 0).
    rng: u32,
    bp_b0: f32,
    bp_b2: f32,
    bp_a1: f32,
    bp_a2: f32,
    bp_x1: f32,
    bp_x2: f32,
    bp_y1: f32,
    bp_y2: f32,
}

impl Voice {
    fn finished(&self) -> bool {
        self.delay_samples == 0 && self.pos >= self.dur_samples
    }

    /// Next sample, or 0 while delayed / finished.
    fn next_sample(&mut self, sample_rate: f32) -> f32 {
        if self.delay_samples > 0 {
            self.delay_samples -= 1;
            return 0.0;
        }
        if self.pos >= self.dur_samples {
            return 0.0;
        }
        let gain = if self.pos < self.attack_samples {
            // Linear attack 0 -> vol (mockup: linearRamp over 6 ms).
            self.vol * (self.pos + 1) as f32 / self.attack_samples as f32
        } else {
            let g = self.env;
            self.env *= self.decay_step;
            g
        };
        let value = match self.wave {
            Wave::Noise => self.next_noise(),
            wave => wave_value(wave, self.phase),
        };
        if self.wave != Wave::Noise {
            self.phase += self.freq / sample_rate;
            if self.phase >= 1.0 {
                self.phase -= self.phase.floor();
            }
            self.freq *= self.freq_step;
        }
        self.pos += 1;
        value * gain
    }

    fn next_noise(&mut self) -> f32 {
        // xorshift32 white noise in [-1, 1), then the band-pass.
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        let white = (x >> 8) as f32 / 8_388_608.0 - 1.0;
        let y = self.bp_b0 * white + self.bp_b2 * self.bp_x2
            - self.bp_a1 * self.bp_y1
            - self.bp_a2 * self.bp_y2;
        self.bp_x2 = self.bp_x1;
        self.bp_x1 = white;
        self.bp_y2 = self.bp_y1;
        self.bp_y1 = y;
        y
    }
}

fn wave_value(wave: Wave, phase: f32) -> f32 {
    match wave {
        Wave::Sine => (phase * std::f32::consts::TAU).sin(),
        // Starts at 0 rising, like WebAudio's triangle.
        Wave::Triangle => {
            if phase < 0.25 {
                4.0 * phase
            } else if phase < 0.75 {
                2.0 - 4.0 * phase
            } else {
                4.0 * phase - 4.0
            }
        }
        Wave::Square => {
            if phase < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
        Wave::Sawtooth => 2.0 * phase - 1.0,
        Wave::Noise => 0.0, // handled by Voice::next_noise
    }
}

/// The fixed voice pool. No allocation after construction.
struct Synth {
    voices: [Option<Voice>; MAX_VOICES],
    sample_rate: u32,
    rng: u32,
}

impl Synth {
    fn new() -> Self {
        Synth {
            voices: [None; MAX_VOICES],
            sample_rate: DEFAULT_SAMPLE_RATE,
            rng: 0x2545_F491,
        }
    }

    fn next_rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / 16_777_216.0
    }

    fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.is_some()).count()
    }

    #[cfg(target_os = "android")]
    fn clear(&mut self) {
        self.voices = [None; MAX_VOICES];
    }

    /// Free slot after pruning wall-clock-expired ghosts, or `None` when
    /// the pool is genuinely full (the new sound is then dropped).
    fn free_slot(&mut self) -> Option<usize> {
        let now = Instant::now();
        for slot in self.voices.iter_mut() {
            if let Some(v) = slot {
                if v.finished() || v.deadline <= now {
                    *slot = None;
                }
            }
        }
        self.voices.iter().position(|v| v.is_none())
    }

    fn enqueue_tone(&mut self, spec: ToneSpec, pitch_mul: f32) {
        if spec.wave == Wave::Noise {
            let center = if spec.freq.is_finite() && spec.freq > 0.0 {
                spec.freq
            } else {
                NOISE_CENTER_HZ
            };
            self.enqueue_noise(spec.dur, spec.vol, spec.delay, center);
            return;
        }
        if !spec.freq.is_finite() || spec.freq <= 0.0 {
            return;
        }
        let sr = self.sample_rate as f32;
        let jitter = 1.0 + (self.next_rand() - 0.5) * 0.02;
        let freq = (spec.freq * pitch_mul * jitter).clamp(20.0, sr * 0.45);
        let freq_end = match spec.freq_end {
            // Mockup: freqEnd gets the pitch multiplier but no jitter,
            // floored at 20 Hz.
            Some(end) if end.is_finite() && end > 0.0 => {
                (end * pitch_mul).max(20.0).clamp(20.0, sr * 0.45)
            }
            _ => freq,
        };
        self.enqueue_voice(
            spec.wave, freq, freq_end, spec.dur, spec.vol, spec.delay, true,
        );
    }

    fn enqueue_noise(&mut self, dur: f32, vol: f32, delay: f32, center_hz: f32) {
        self.enqueue_voice(Wave::Noise, center_hz, center_hz, dur, vol, delay, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_voice(
        &mut self,
        wave: Wave,
        freq: f32,
        freq_end: f32,
        dur: f32,
        vol: f32,
        delay: f32,
        attack: bool,
    ) {
        if !dur.is_finite() || !vol.is_finite() || vol <= 0.0 {
            return;
        }
        let dur = dur.clamp(0.01, 1.5);
        let vol = vol.clamp(0.0, 1.0);
        let delay = if delay.is_finite() {
            delay.clamp(0.0, 2.0)
        } else {
            0.0
        };
        let Some(slot) = self.free_slot() else { return };
        let sr = self.sample_rate as f32;
        let dur_samples = ((dur * sr).round() as u32).max(1);
        let attack_samples = if attack {
            ((ATTACK_SEC * sr).round() as u32).min(dur_samples)
        } else {
            0 // noiseHit starts at full gain in the mockup
        };
        let decay_span = dur_samples.saturating_sub(attack_samples);
        let decay_step = if decay_span > 0 {
            // Exponential decay from vol to 0.0001 across the decay span.
            (0.0001f32 / vol).min(1.0).powf(1.0 / decay_span as f32)
        } else {
            1.0
        };
        let freq_step = if dur_samples > 1 && (freq_end - freq).abs() > f32::EPSILON {
            (freq_end / freq).powf(1.0 / dur_samples as f32)
        } else {
            1.0
        };
        // RBJ band-pass, constant 0 dB peak gain (WebAudio biquad type).
        let (bp_b0, bp_b2, bp_a1, bp_a2) = if wave == Wave::Noise {
            let w0 = std::f32::consts::TAU * freq.clamp(40.0, sr * 0.45) / sr;
            let alpha = w0.sin() / (2.0 * NOISE_Q);
            let a0 = 1.0 + alpha;
            (
                alpha / a0,
                -alpha / a0,
                -2.0 * w0.cos() / a0,
                (1.0 - alpha) / a0,
            )
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };
        let seed = {
            let r = self.next_rand();
            ((r * u32::MAX as f32) as u32) | 1
        };
        self.voices[slot] = Some(Voice {
            wave,
            phase: 0.0,
            freq,
            freq_step,
            vol,
            env: vol,
            decay_step,
            attack_samples,
            dur_samples,
            pos: 0,
            delay_samples: (delay * sr).round() as u32,
            deadline: Instant::now() + Duration::from_secs_f32(delay + dur + 0.5),
            rng: seed,
            bp_b0,
            bp_b2,
            bp_a1,
            bp_a2,
            bp_x1: 0.0,
            bp_x2: 0.0,
            bp_y1: 0.0,
            bp_y2: 0.0,
        });
    }

    /// Mix all voices into `out` (mono float), applying the master gain.
    /// Allocates nothing; finished voices free their slot.
    fn render(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        let sr = self.sample_rate as f32;
        for slot in self.voices.iter_mut() {
            if let Some(voice) = slot {
                for sample in out.iter_mut() {
                    *sample += voice.next_sample(sr);
                    if voice.finished() {
                        break;
                    }
                }
                if voice.finished() {
                    *slot = None;
                }
            }
        }
        for sample in out.iter_mut() {
            *sample = (*sample * MASTER_GAIN).clamp(-1.0, 1.0);
        }
    }
}

/// Sound-effect engine. See the module docs for integration notes.
pub struct AudioEngine {
    /// Declared before `inner` so the stream (and its callback) is torn
    /// down before the synth it points into.
    #[cfg(target_os = "android")]
    stream: Mutex<Option<android::AndroidStream>>,
    inner: Arc<Mutex<Synth>>,
    enabled: AtomicBool,
    pitch_stage: AtomicU8,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        AudioEngine {
            #[cfg(target_os = "android")]
            stream: Mutex::new(None),
            inner: Arc::new(Mutex::new(Synth::new())),
            enabled: AtomicBool::new(true),
            pitch_stage: AtomicU8::new(0),
        }
    }

    /// SOUND switch. Disabling drops *new* sounds; already-sounding
    /// voices ring out, matching the mockup's `soundOn` gate.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Result pitch stage, clamped to 0..=6.
    pub fn set_pitch_stage(&self, stage: u8) {
        self.pitch_stage.store(stage.min(6), Ordering::Relaxed);
    }

    pub fn pitch_stage(&self) -> u8 {
        self.pitch_stage.load(Ordering::Relaxed)
    }

    fn lock_synth(&self) -> MutexGuard<'_, Synth> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queue one tone. Dropped silently when disabled or the pool is full.
    pub fn tone(&self, spec: ToneSpec) {
        if !self.enabled() {
            return;
        }
        let pm = pitch_multiplier(self.pitch_stage());
        self.lock_synth().enqueue_tone(spec, pm);
    }

    /// Mockup `noiseHit(dur, vol)`: band-passed noise burst, no pitch.
    pub fn noise_hit(&self, dur: f32, vol: f32) {
        if !self.enabled() {
            return;
        }
        self.lock_synth()
            .enqueue_noise(dur, vol, 0.0, NOISE_CENTER_HZ);
    }

    /// Mockup `keySound(d, level, vol)`: timbre per digit key, pitch from
    /// calculation progress. `'.'` uses the sine timbre a step higher.
    /// Other characters are ignored.
    pub fn key_sound(&self, d: char, level: u32, vol: f32) {
        let base = progress_freq(level);
        // (wave, dur multiplier, freq-end ratio, sub, harm, noise)
        let timbre: (Wave, f32, Option<f32>, bool, bool, bool) = match d {
            '0' => (Wave::Sine, 1.0, None, false, false, false),
            '1' => (Wave::Triangle, 1.0, None, false, false, false),
            '2' => (Wave::Square, 0.7, None, false, false, false),
            '3' => (Wave::Sawtooth, 1.0, Some(0.7), false, false, false),
            '4' => (Wave::Noise, 1.0, None, false, false, true),
            '5' => (Wave::Sine, 1.0, None, true, false, false),
            '6' => (Wave::Square, 0.85, Some(0.55), false, false, false),
            '7' => (Wave::Triangle, 1.0, Some(1.6), false, false, false),
            '8' => (Wave::Sine, 1.0, None, false, true, false),
            '9' => (Wave::Sawtooth, 0.45, Some(0.85), false, false, false),
            '.' => {
                self.tone(ToneSpec::new(base * 1.19, Wave::Sine, 0.11, vol));
                return;
            }
            _ => return,
        };
        let (wave, dur_mul, end_ratio, sub, harm, noise) = timbre;
        let dur = 0.11 * dur_mul;
        if noise {
            self.noise_hit(dur + 0.06, vol);
            return;
        }
        let mut spec = ToneSpec::new(base, wave, dur, vol);
        if let Some(ratio) = end_ratio {
            spec = spec.with_freq_end(base * ratio);
        }
        self.tone(spec);
        if sub {
            self.tone(ToneSpec::new(base / 2.0, Wave::Sine, dur, vol * 0.7));
        }
        if harm {
            self.tone(ToneSpec::new(base * 2.0, Wave::Sine, dur * 0.7, vol * 0.35));
        }
    }

    /// Operator-key press (mockup: square blip + low sine at half the
    /// progress pitch).
    pub fn operator_sound(&self, level: u32) {
        self.tone(ToneSpec::new(330.0, Wave::Square, 0.06, 0.10).with_freq_end(240.0));
        self.tone(ToneSpec::new(
            progress_freq(level) * 0.5,
            Wave::Sine,
            0.10,
            0.12,
        ));
    }

    /// Mockup `landingThud(big, mid)`: low sine drop + triangle body.
    /// The mockup scales the light/mid volumes by its intensity factor
    /// `F()`; here that factor is fixed at 1.0 (volumes 0.32 / 0.38).
    pub fn landing_thud(&self, big: bool, mid: bool) {
        let (freq, freq_end, dur, vol) = if big {
            (120.0, 34.0, 0.22, 0.50)
        } else if mid {
            (112.0, 38.0, 0.17, 0.38)
        } else {
            (105.0, 42.0, 0.13, 0.32)
        };
        self.tone(ToneSpec::new(freq, Wave::Sine, dur, vol).with_freq_end(freq_end));
        let (body_freq, body_vol) = if big {
            (68.0, 0.22)
        } else if mid {
            (78.0, 0.16)
        } else {
            (78.0, 0.11)
        };
        self.tone(ToneSpec::new(body_freq, Wave::Triangle, 0.09, body_vol));
    }

    /// Mockup `impactSnap()`: the slow-motion pitch dive of the impact
    /// frame, with a short square attack and a noise tick.
    pub fn impact_snap(&self) {
        self.tone(ToneSpec::new(660.0, Wave::Sine, 0.30, 0.34).with_freq_end(74.0));
        self.tone(ToneSpec::new(1320.0, Wave::Triangle, 0.24, 0.11).with_freq_end(148.0));
        self.tone(ToneSpec::new(148.0, Wave::Sine, 0.30, 0.26).with_freq_end(36.0));
        self.tone(ToneSpec::new(210.0, Wave::Square, 0.045, 0.14).with_freq_end(60.0));
        self.noise_hit(0.04, 0.08);
    }

    /// Error sound: two falling tones over a noise wash (mockup values).
    pub fn error_sound(&self) {
        self.tone(ToneSpec::new(220.0, Wave::Sawtooth, 0.18, 0.13).with_freq_end(110.0));
        self.tone(
            ToneSpec::new(147.0, Wave::Sine, 0.26, 0.16)
                .with_freq_end(92.0)
                .with_delay(0.10),
        );
        self.noise_hit(0.14, 0.09);
    }

    /// One ×÷-repeat hit. `progress` is 0..=1 through the repeat;
    /// `milestone` (a digit-count change) adds the two square step-up
    /// tones. `mid` is the quieter mid-result variant. The mockup adds
    /// no extra audio on `last` (only stronger vibration), so `last` is
    /// accepted for call-site symmetry and does not change the sound.
    /// The mockup's extra +220 Hz for a two-digit jump is not modelled.
    pub fn tick_sound(&self, progress: f32, milestone: bool, last: bool, mid: bool) {
        let _ = last;
        let p = progress.clamp(0.0, 1.0);
        let wave = if mid { Wave::Sine } else { Wave::Triangle };
        let vol = if mid {
            0.08
        } else if milestone {
            0.15
        } else {
            0.10
        };
        self.tone(ToneSpec::new(540.0 + 460.0 * p, wave, 0.05, vol));
        if milestone {
            self.tone(ToneSpec::new(880.0 + 320.0 * p, Wave::Square, 0.07, 0.07));
            self.tone(ToneSpec::new(1500.0 + 600.0 * p, Wave::Square, 0.03, 0.05));
        }
    }

    /// One dense payout count-up tick (mockup: square 660→1180 Hz over
    /// the count). On `last`, adds a closing triangle; the mockup pitches
    /// that from the heat level, which this API does not receive, so it
    /// uses `progress_freq(2) * 1.5` — call `tone()` directly if the
    /// exact heat pitch is needed.
    pub fn payout_tick(&self, progress: f32, last: bool) {
        let p = progress.clamp(0.0, 1.0);
        self.tone(ToneSpec::new(660.0 + 520.0 * p, Wave::Square, 0.028, 0.05));
        if last {
            self.tone(ToneSpec::new(
                progress_freq(2) * 1.5,
                Wave::Triangle,
                0.20,
                0.16,
            ));
        }
    }

    /// Render mono float samples. On Android the AAudio callback does
    /// this; exposed for host tests and diagnostics. Renders queued
    /// voices even while disabled (see `set_enabled`).
    pub fn render(&self, out: &mut [f32]) {
        self.lock_synth().render(out);
    }

    /// Voices currently in the pool (sounding or delayed).
    pub fn active_voices(&self) -> usize {
        self.lock_synth().active_voices()
    }

    /// Sample rate the synth is rendering at (the stream's actual rate
    /// after `start_android`, 48000 before / on host).
    pub fn sample_rate(&self) -> u32 {
        self.lock_synth().sample_rate
    }

    /// Whether the AAudio stream is up (always false on host).
    pub fn stream_running(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            let guard = self.stream.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().is_some_and(|s| !s.failed())
        }
        #[cfg(not(target_os = "android"))]
        {
            false
        }
    }

    /// Start the AAudio output stream (float mono, 48 kHz requested,
    /// low-latency performance mode, shared). Idempotent; if a previous
    /// stream reported an error (e.g. device disconnect) it is torn down
    /// and reopened. Any failure leaves the engine silent but usable —
    /// never panics. No-op off Android.
    pub fn start_android(&self) {
        #[cfg(target_os = "android")]
        {
            let mut guard = self.stream.lock().unwrap_or_else(|e| e.into_inner());
            if guard.as_ref().is_some_and(|s| !s.failed()) {
                return;
            }
            *guard = None; // drop a failed stream before reopening
            if let Ok(stream) = android::AndroidStream::start(self.inner.clone()) {
                *guard = Some(stream);
            }
        }
    }
}

/// AAudio FFI. Signatures and constants checked against the NDK r27c
/// `aaudio/AAudio.h` in `~/workspace/android-build` (API 26+, matching
/// minSdk 26).
#[cfg(target_os = "android")]
mod android {
    use super::*;
    use std::ffi::c_void;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::ptr;
    use std::sync::atomic::AtomicBool;
    use std::sync::TryLockError;

    #[repr(C)]
    struct AAudioStream {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct AAudioStreamBuilder {
        _private: [u8; 0],
    }

    type DataCallback = extern "C" fn(
        stream: *mut AAudioStream,
        user_data: *mut c_void,
        audio_data: *mut c_void,
        num_frames: i32,
    ) -> i32;
    type ErrorCallback =
        extern "C" fn(stream: *mut AAudioStream, user_data: *mut c_void, error: i32);

    // From AAudio.h enums.
    const AAUDIO_OK: i32 = 0;
    const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
    const AAUDIO_FORMAT_PCM_FLOAT: i32 = 2;
    const AAUDIO_SHARING_MODE_SHARED: i32 = 1;
    const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
    const AAUDIO_CALLBACK_RESULT_CONTINUE: i32 = 0;

    #[link(name = "aaudio")]
    extern "C" {
        fn AAudio_createStreamBuilder(builder: *mut *mut AAudioStreamBuilder) -> i32;
        fn AAudioStreamBuilder_delete(builder: *mut AAudioStreamBuilder) -> i32;
        fn AAudioStreamBuilder_setDirection(builder: *mut AAudioStreamBuilder, direction: i32);
        fn AAudioStreamBuilder_setFormat(builder: *mut AAudioStreamBuilder, format: i32);
        fn AAudioStreamBuilder_setChannelCount(builder: *mut AAudioStreamBuilder, count: i32);
        fn AAudioStreamBuilder_setSampleRate(builder: *mut AAudioStreamBuilder, rate: i32);
        fn AAudioStreamBuilder_setSharingMode(builder: *mut AAudioStreamBuilder, mode: i32);
        fn AAudioStreamBuilder_setPerformanceMode(builder: *mut AAudioStreamBuilder, mode: i32);
        fn AAudioStreamBuilder_setDataCallback(
            builder: *mut AAudioStreamBuilder,
            callback: Option<DataCallback>,
            user_data: *mut c_void,
        );
        fn AAudioStreamBuilder_setErrorCallback(
            builder: *mut AAudioStreamBuilder,
            callback: Option<ErrorCallback>,
            user_data: *mut c_void,
        );
        fn AAudioStreamBuilder_openStream(
            builder: *mut AAudioStreamBuilder,
            stream: *mut *mut AAudioStream,
        ) -> i32;
        fn AAudioStream_close(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_requestStart(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_requestStop(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_getSampleRate(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_getChannelCount(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_getFormat(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_getFramesPerBurst(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_setBufferSizeInFrames(stream: *mut AAudioStream, frames: i32) -> i32;
    }

    /// Data callback: no allocation, no blocking lock, no panic escape.
    extern "C" fn data_callback(
        _stream: *mut AAudioStream,
        user_data: *mut c_void,
        audio_data: *mut c_void,
        num_frames: i32,
    ) -> i32 {
        if user_data.is_null() || audio_data.is_null() || num_frames <= 0 {
            return AAUDIO_CALLBACK_RESULT_CONTINUE;
        }
        // SAFETY: user_data is the Arc<Mutex<Synth>> leaked in start();
        // it stays alive until Drop closes the stream and reclaims it.
        // The stream was verified float mono, so num_frames f32s is exact.
        let synth = unsafe { &*(user_data as *const Mutex<Synth>) };
        let out =
            unsafe { std::slice::from_raw_parts_mut(audio_data as *mut f32, num_frames as usize) };
        let guard = match synth.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        match guard {
            Some(mut guard) => {
                let rendered = catch_unwind(AssertUnwindSafe(|| guard.render(&mut *out)));
                if rendered.is_err() {
                    out.fill(0.0);
                }
            }
            None => out.fill(0.0),
        }
        AAUDIO_CALLBACK_RESULT_CONTINUE
    }

    extern "C" fn error_callback(_stream: *mut AAudioStream, user_data: *mut c_void, _error: i32) {
        if user_data.is_null() {
            return;
        }
        // SAFETY: user_data is the Arc<AtomicBool> leaked in start(),
        // reclaimed in Drop after the stream is closed.
        let failed = unsafe { &*(user_data as *const AtomicBool) };
        failed.store(true, Ordering::Relaxed);
    }

    pub struct AndroidStream {
        stream: *mut AAudioStream,
        /// Leaked `Arc<Mutex<Synth>>` handed to the data callback.
        synth_raw: *const Mutex<Synth>,
        failed: Arc<AtomicBool>,
        /// Leaked clone of `failed` handed to the error callback.
        failed_raw: *const AtomicBool,
    }

    // SAFETY: the raw pointers are only dereferenced by AAudio callbacks
    // and by Drop, which stops/closes the stream before reclaiming them.
    unsafe impl Send for AndroidStream {}

    impl AndroidStream {
        pub fn failed(&self) -> bool {
            self.failed.load(Ordering::Relaxed)
        }

        pub fn start(synth: Arc<Mutex<Synth>>) -> Result<Self, ()> {
            let failed = Arc::new(AtomicBool::new(false));
            let synth_raw = Arc::into_raw(synth);
            let failed_raw = Arc::into_raw(failed.clone());
            // SAFETY: all pointers below are either null-checked results
            // from AAudio or the leaked Arcs above, reclaimed on every
            // failure path after the stream (if any) is closed.
            unsafe {
                let mut builder: *mut AAudioStreamBuilder = ptr::null_mut();
                if AAudio_createStreamBuilder(&mut builder) != AAUDIO_OK || builder.is_null() {
                    Self::reclaim(synth_raw, failed_raw);
                    return Err(());
                }
                AAudioStreamBuilder_setDirection(builder, AAUDIO_DIRECTION_OUTPUT);
                AAudioStreamBuilder_setFormat(builder, AAUDIO_FORMAT_PCM_FLOAT);
                AAudioStreamBuilder_setChannelCount(builder, 1);
                AAudioStreamBuilder_setSampleRate(builder, DEFAULT_SAMPLE_RATE as i32);
                AAudioStreamBuilder_setSharingMode(builder, AAUDIO_SHARING_MODE_SHARED);
                AAudioStreamBuilder_setPerformanceMode(
                    builder,
                    AAUDIO_PERFORMANCE_MODE_LOW_LATENCY,
                );
                AAudioStreamBuilder_setDataCallback(
                    builder,
                    Some(data_callback),
                    synth_raw as *mut c_void,
                );
                AAudioStreamBuilder_setErrorCallback(
                    builder,
                    Some(error_callback),
                    failed_raw as *mut c_void,
                );
                let mut stream: *mut AAudioStream = ptr::null_mut();
                let opened = AAudioStreamBuilder_openStream(builder, &mut stream);
                AAudioStreamBuilder_delete(builder);
                if opened != AAUDIO_OK || stream.is_null() {
                    Self::reclaim(synth_raw, failed_raw);
                    return Err(());
                }
                // The callback assumes float mono; refuse anything else.
                if AAudioStream_getFormat(stream) != AAUDIO_FORMAT_PCM_FLOAT
                    || AAudioStream_getChannelCount(stream) != 1
                {
                    AAudioStream_close(stream);
                    Self::reclaim(synth_raw, failed_raw);
                    return Err(());
                }
                // Adopt the actual rate and drop anything queued before
                // the stream existed, before the callback can run.
                let rate = AAudioStream_getSampleRate(stream);
                {
                    let synth_ref = &*synth_raw;
                    let mut guard = synth_ref.lock().unwrap_or_else(|e| e.into_inner());
                    if rate > 0 {
                        guard.sample_rate = rate as u32;
                    }
                    guard.clear();
                }
                let burst = AAudioStream_getFramesPerBurst(stream);
                if burst > 0 {
                    // Two bursts of buffer: the usual low-latency sizing.
                    AAudioStream_setBufferSizeInFrames(stream, burst * 2);
                }
                if AAudioStream_requestStart(stream) != AAUDIO_OK {
                    AAudioStream_close(stream);
                    Self::reclaim(synth_raw, failed_raw);
                    return Err(());
                }
                Ok(AndroidStream {
                    stream,
                    synth_raw,
                    failed,
                    failed_raw,
                })
            }
        }

        /// SAFETY: stream must already be closed (or never opened), so no
        /// callback can still touch these pointers.
        unsafe fn reclaim(synth_raw: *const Mutex<Synth>, failed_raw: *const AtomicBool) {
            drop(Arc::from_raw(synth_raw));
            drop(Arc::from_raw(failed_raw));
        }
    }

    impl Drop for AndroidStream {
        fn drop(&mut self) {
            // SAFETY: stop + close guarantee no callback runs afterwards;
            // only then are the leaked Arcs reclaimed.
            unsafe {
                if !self.stream.is_null() {
                    AAudioStream_requestStop(self.stream);
                    AAudioStream_close(self.stream);
                    self.stream = ptr::null_mut();
                }
                Self::reclaim(self.synth_raw, self.failed_raw);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(buf: &[f32]) -> f32 {
        buf.iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn pitch_multiplier_stages() {
        assert_eq!(pitch_multiplier(0), 1.0);
        assert!((pitch_multiplier(1) - 2f32.powf(2.0 / 12.0)).abs() < 1e-6);
        assert!((pitch_multiplier(6) - 2f32.powf(14.0 / 12.0)).abs() < 1e-6);
        assert_eq!(pitch_multiplier(99), pitch_multiplier(6));
    }

    #[test]
    fn progress_freq_curve() {
        assert!((progress_freq(0) - 523.25).abs() < 0.01);
        assert!((progress_freq(1) - 523.25).abs() < 0.01);
        assert!((progress_freq(2) - 523.25 * 2f32.powf(2.0 / 12.0)).abs() < 0.01);
        assert!((progress_freq(6) - 1046.5).abs() < 0.01);
        assert!((progress_freq(100) - 1046.5).abs() < 0.01);
    }

    #[test]
    fn voice_pool_caps_at_32_without_stopping_earlier() {
        let engine = AudioEngine::new();
        for _ in 0..40 {
            engine.tone(ToneSpec::new(440.0, Wave::Sine, 0.5, 0.1));
        }
        assert_eq!(engine.active_voices(), MAX_VOICES);
    }

    #[test]
    fn disabled_drops_new_sounds() {
        let engine = AudioEngine::new();
        engine.set_enabled(false);
        assert!(!engine.enabled());
        engine.tone(ToneSpec::new(440.0, Wave::Sine, 0.1, 0.2));
        engine.key_sound('5', 1, 0.2);
        engine.noise_hit(0.1, 0.2);
        assert_eq!(engine.active_voices(), 0);
        engine.set_enabled(true);
        engine.tone(ToneSpec::new(440.0, Wave::Sine, 0.1, 0.2));
        assert_eq!(engine.active_voices(), 1);
    }

    #[test]
    fn render_is_audible_and_decays() {
        let engine = AudioEngine::new();
        engine.tone(ToneSpec::new(440.0, Wave::Sine, 0.2, 0.5));
        let mut first = vec![0.0f32; 2400]; // 50 ms at 48 kHz
        engine.render(&mut first);
        assert!(peak(&first) > 0.05, "peak {}", peak(&first));
        let mut rest = vec![0.0f32; 7200];
        engine.render(&mut rest);
        let last = &rest[rest.len() - 2400..];
        assert!(peak(last) < peak(&first) * 0.2, "last peak {}", peak(last));
        assert_eq!(engine.active_voices(), 0);
    }

    #[test]
    fn master_gain_applies() {
        let engine = AudioEngine::new();
        engine.tone(ToneSpec::new(440.0, Wave::Square, 0.1, 0.2));
        let mut buf = vec![0.0f32; 4800];
        engine.render(&mut buf);
        assert!(peak(&buf) <= 0.1001, "peak {}", peak(&buf));
        assert!(peak(&buf) > 0.09, "peak {}", peak(&buf));
    }

    #[test]
    fn delay_postpones_start() {
        let engine = AudioEngine::new();
        engine.tone(ToneSpec::new(440.0, Wave::Sine, 0.1, 0.5).with_delay(0.05));
        let mut before = vec![0.0f32; 1920]; // 40 ms < delay
        engine.render(&mut before);
        assert!(before.iter().all(|s| *s == 0.0));
        let mut after = vec![0.0f32; 4800];
        engine.render(&mut after);
        assert!(peak(&after) > 0.05);
    }

    #[test]
    fn pitch_stage_raises_frequency() {
        let crossings = |stage: u8| {
            let engine = AudioEngine::new();
            engine.set_pitch_stage(stage);
            assert_eq!(engine.pitch_stage(), stage.min(6));
            engine.tone(ToneSpec::new(440.0, Wave::Sine, 0.1, 0.5));
            let mut buf = vec![0.0f32; 4800];
            engine.render(&mut buf);
            buf.windows(2)
                .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
                .count()
        };
        let base = crossings(0);
        let raised = crossings(6);
        assert!(raised > base * 3 / 2, "base {base} raised {raised}");
    }

    #[test]
    fn key_sound_timbres_queue_voices() {
        for d in '0'..='9' {
            let engine = AudioEngine::new();
            engine.key_sound(d, 3, 0.2);
            assert!(engine.active_voices() >= 1, "digit {d}");
        }
        let sub = AudioEngine::new();
        sub.key_sound('5', 1, 0.2);
        assert_eq!(sub.active_voices(), 2);
        let harm = AudioEngine::new();
        harm.key_sound('8', 1, 0.2);
        assert_eq!(harm.active_voices(), 2);
        let noise = AudioEngine::new();
        noise.key_sound('4', 1, 0.2);
        assert_eq!(noise.active_voices(), 1);
        let mut buf = vec![0.0f32; 4800];
        noise.render(&mut buf);
        assert!(peak(&buf) > 0.001, "noise peak {}", peak(&buf));
        let dot = AudioEngine::new();
        dot.key_sound('.', 1, 0.2);
        assert_eq!(dot.active_voices(), 1);
        let other = AudioEngine::new();
        other.key_sound('x', 1, 0.2);
        assert_eq!(other.active_voices(), 0);
    }

    #[test]
    fn noise_hit_queues_and_decays() {
        let engine = AudioEngine::new();
        engine.noise_hit(0.1, 0.3);
        assert_eq!(engine.active_voices(), 1);
        let mut buf = vec![0.0f32; 4800];
        engine.render(&mut buf);
        assert!(peak(&buf) > 0.001);
        assert_eq!(engine.active_voices(), 0);
    }

    #[test]
    fn helpers_queue_expected_voices() {
        let cases: Vec<(Box<dyn Fn(&AudioEngine)>, usize)> = vec![
            (Box::new(|e| e.operator_sound(3)), 2),
            (Box::new(|e| e.landing_thud(true, false)), 2),
            (Box::new(|e| e.landing_thud(false, true)), 2),
            (Box::new(|e| e.landing_thud(false, false)), 2),
            (Box::new(|e| e.impact_snap()), 5),
            (Box::new(|e| e.error_sound()), 3),
            (Box::new(|e| e.tick_sound(0.5, false, false, false)), 1),
            (Box::new(|e| e.tick_sound(0.5, true, false, false)), 3),
            (Box::new(|e| e.tick_sound(0.5, false, true, true)), 1),
            (Box::new(|e| e.payout_tick(0.5, false)), 1),
            (Box::new(|e| e.payout_tick(1.0, true)), 2),
        ];
        for (call, expected) in cases {
            let engine = AudioEngine::new();
            call(&engine);
            assert_eq!(engine.active_voices(), expected);
        }
    }

    #[test]
    fn sweep_voice_finishes() {
        let engine = AudioEngine::new();
        engine.tone(ToneSpec::new(660.0, Wave::Sine, 0.3, 0.34).with_freq_end(74.0));
        let mut buf = vec![0.0f32; 48000];
        engine.render(&mut buf);
        assert!(peak(&buf) > 0.05);
        assert_eq!(engine.active_voices(), 0);
    }

    #[test]
    fn start_android_is_noop_on_host() {
        let engine = AudioEngine::new();
        engine.start_android();
        assert!(!engine.stream_running());
        assert_eq!(engine.sample_rate(), DEFAULT_SAMPLE_RATE);
    }
}
