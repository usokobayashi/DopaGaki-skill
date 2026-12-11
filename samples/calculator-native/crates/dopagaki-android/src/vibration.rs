//! Vibration via JNI: `Activity.getSystemService("vibrator")` →
//! `android.os.Vibrator`, driven with `VibrationEffect` (API 26+, matching
//! minSdk 26; the `VIBRATE` permission is already in the manifest).
//!
//! Patterns follow the mockup's `navigator.vibrate` calls, with amplitudes
//! added for strength gradation (the web API has none). Timings alternate
//! on/off starting with ON, exactly like `navigator.vibrate`:
//! `[35, 40, 25]` means buzz 35 ms, pause 40 ms, buzz 25 ms.
//!
//! Everything is best-effort: no vibrator service, a null activity, or a
//! Java exception all degrade to silence — exceptions are cleared and
//! nothing here panics. On non-Android targets every method is a no-op,
//! so call sites need no `cfg`.
//!
//! Integration (parent side): create one `Vibrator`, call
//! `initialize_android(vm, activity)` once with the `JavaVM*` and the
//! NativeActivity `jobject` (`AndroidApp::vm_as_ptr()` /
//! `activity_as_ptr()` in android-activity 0.6), then call
//! `vibrate(kind)` / `vibrate_pattern(..)` from the places the mockup
//! calls `vibrate(...)`. All methods take `&self`; the resolved
//! `Vibrator` service is kept as a JNI global reference.

use std::ffi::c_void;
#[cfg(target_os = "android")]
use std::sync::{Arc, Mutex};

/// Named vibration patterns. See [`VibeKind::pattern`] for the exact
/// timings/amplitudes; the mockup labels are noted per variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VibeKind {
    /// Mockup "TICK（弱）": 8 ms, weak.
    TickWeak,
    /// Mockup "TICK": 10 ms (also the payout intermediate tick).
    Tick,
    /// Mockup "TICK（×÷リピート）": 6 / 15 / 16 ms depending on
    /// milestone/last. This kind is fixed at 12 ms; call
    /// [`Vibrator::vibrate_pattern`] with the exact value if the
    /// distinction matters.
    TickRepeat,
    /// Mockup "THUD（軽）": 14 ms.
    ThudLight,
    /// Mockup "THUD": 20 ms (the 18 ms variant is folded into this).
    Thud,
    /// Mockup "THUD + QUICK_RISE" (result landing): 35 / 40 / 25 ms.
    ThudQuickRise,
    /// Payout final wave, mockup "THUD + QUICK_RISE" 25 / 30 / 20 ms.
    /// Intermediate payout ticks are [`VibeKind::Tick`] (10 ms).
    PayoutTick,
    /// Mockup "QUICK_FALL（エラー）": 30 / 40 / 30 ms.
    QuickFall,
    /// Block-breaker item pickup. Not in the mockup; provisional
    /// two-pulse pattern, tune on device.
    Item,
    /// Block-breaker ball launch. Not in the mockup; provisional
    /// rising two-pulse pattern, tune on device.
    Launch,
}

impl VibeKind {
    /// `(timings_ms, amplitudes)`: timings alternate on/off starting with
    /// ON; amplitudes align with timings (0 on the off segments).
    pub fn pattern(self) -> (&'static [u64], &'static [i32]) {
        match self {
            VibeKind::TickWeak => (&[8], &[90]),
            VibeKind::Tick => (&[10], &[160]),
            VibeKind::TickRepeat => (&[12], &[150]),
            VibeKind::ThudLight => (&[14], &[170]),
            VibeKind::Thud => (&[20], &[230]),
            VibeKind::ThudQuickRise => (&[35, 40, 25], &[255, 0, 200]),
            VibeKind::PayoutTick => (&[25, 30, 20], &[230, 0, 190]),
            VibeKind::QuickFall => (&[30, 40, 30], &[200, 0, 160]),
            VibeKind::Item => (&[18, 30, 18], &[180, 0, 220]),
            VibeKind::Launch => (&[15, 25, 35], &[140, 0, 255]),
        }
    }
}

/// Default amplitude for ON segments when the caller does not supply one.
#[cfg(any(target_os = "android", test))]
const DEFAULT_AMPLITUDE: i32 = 200;
/// Segment cap for one pattern; longer requests are truncated.
#[cfg(any(target_os = "android", test))]
const MAX_SEGMENTS: usize = 32;

/// Convert an on/off-first pattern into `VibrationEffect.createWaveform`
/// arrays, whose first timing is an initial delay. Amplitudes align with
/// `timings_ms`; missing entries default to [`DEFAULT_AMPLITUDE`] on ON
/// segments and 0 on OFF segments. Values are clamped to what
/// `createWaveform` accepts (timings ≥ 0, amplitudes 0..=255) so it
/// cannot throw `IllegalArgumentException` on our input. Returns empty
/// vecs when there is nothing to vibrate.
#[cfg(any(target_os = "android", test))]
fn waveform_arrays(timings_ms: &[u64], amplitudes: &[i32]) -> (Vec<i64>, Vec<i32>) {
    let n = timings_ms.len().min(MAX_SEGMENTS);
    if n == 0 || timings_ms[..n].iter().all(|t| *t == 0) {
        return (Vec::new(), Vec::new());
    }
    let mut timings = Vec::with_capacity(n + 1);
    let mut amps = Vec::with_capacity(n + 1);
    timings.push(0); // initial delay
    amps.push(0);
    for i in 0..n {
        timings.push(timings_ms[i].min(10_000) as i64);
        let amp = match amplitudes.get(i) {
            Some(a) => (*a).clamp(0, 255),
            None if i % 2 == 0 => DEFAULT_AMPLITUDE,
            None => 0,
        };
        amps.push(amp);
    }
    if amps.iter().all(|a| *a == 0) {
        return (Vec::new(), Vec::new());
    }
    (timings, amps)
}

/// JNI vibrator handle. See the module docs for integration notes.
pub struct Vibrator {
    #[cfg(target_os = "android")]
    state: Mutex<Option<Arc<android::AndroidVibrator>>>,
}

impl Default for Vibrator {
    fn default() -> Self {
        Self::new()
    }
}

impl Vibrator {
    pub fn new() -> Self {
        Vibrator {
            #[cfg(target_os = "android")]
            state: Mutex::new(None),
        }
    }

    /// Resolve and keep the system `Vibrator` service.
    ///
    /// `vm` must be a valid `JavaVM*` and `activity` a valid JNI
    /// reference to the Activity (both as `*mut c_void`), valid for the
    /// duration of this call; null pointers are ignored. The activity
    /// reference itself is not retained — only the resolved vibrator
    /// service, as a global reference. Safe to call again (replaces the
    /// previous service). No-op off Android.
    pub fn initialize_android(&self, vm: *mut c_void, activity: *mut c_void) {
        #[cfg(target_os = "android")]
        {
            if vm.is_null() || activity.is_null() {
                return;
            }
            // SAFETY: caller guarantees both pointers are valid; the
            // activity reference is only used inside this call.
            let resolved = unsafe { android::AndroidVibrator::resolve(vm, activity) };
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            *guard = resolved.map(Arc::new);
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (vm, activity);
        }
    }

    /// Whether a vibrator service has been resolved (always false on
    /// host, and false on Android before `initialize_android` succeeds).
    pub fn is_initialized(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
        }
        #[cfg(not(target_os = "android"))]
        {
            false
        }
    }

    /// Vibrate one named pattern. No-op when uninitialized / off Android.
    pub fn vibrate(&self, kind: VibeKind) {
        let (timings, amplitudes) = kind.pattern();
        self.vibrate_pattern(timings, amplitudes);
    }

    /// Vibrate an explicit pattern: `timings_ms` alternates on/off
    /// starting with ON (like `navigator.vibrate`), `amplitudes` aligns
    /// with it (0..=255 per segment; pass `&[]` for defaults — 200 on,
    /// 0 off). A single segment uses `VibrationEffect.createOneShot`,
    /// longer patterns `createWaveform(..., repeat = -1)`.
    pub fn vibrate_pattern(&self, timings_ms: &[u64], amplitudes: &[i32]) {
        #[cfg(target_os = "android")]
        {
            let state = {
                let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                guard.clone()
            };
            if let Some(state) = state {
                state.vibrate_pattern(timings_ms, amplitudes);
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (timings_ms, amplitudes);
        }
    }
}

/// JNI implementation against the `jni` 0.22 API (checked against the
/// local registry source, jni-0.22.4).
#[cfg(target_os = "android")]
mod android {
    use super::*;
    use jni::errors::Result as JniResult;
    use jni::objects::{Global, JObject};
    use jni::refs::Reference;
    use jni::sys::{jint, jlong, jobject};
    use jni::{jni_sig, jni_str, Env, JValue, JavaVM};

    pub struct AndroidVibrator {
        vm: JavaVM,
        vibrator: Global<JObject<'static>>,
    }

    impl AndroidVibrator {
        /// `activity.getSystemService("vibrator")`, kept as a global ref.
        /// Returns `None` on any failure (exception cleared).
        ///
        /// # Safety
        /// `vm` must be a valid `JavaVM*`, `activity` a valid JNI
        /// reference to an Activity, both for the duration of the call.
        pub unsafe fn resolve(vm: *mut c_void, activity: *mut c_void) -> Option<Self> {
            // SAFETY: non-null checked by the caller; validity is the
            // caller's guarantee. jni 0.22 keeps a process-wide VM
            // singleton, which matches Android's single VM.
            let vm = unsafe { JavaVM::from_raw(vm as *mut jni::sys::JavaVM) };
            let activity_raw = activity as jobject;
            let vibrator = vm
                .attach_current_thread(|env| {
                    let result = resolve_inner(env, activity_raw);
                    if result.is_err() {
                        env.exception_clear();
                    }
                    result
                })
                .ok()??;
            Some(AndroidVibrator { vm, vibrator })
        }

        pub fn vibrate_pattern(&self, timings_ms: &[u64], amplitudes: &[i32]) {
            let _ = self.vm.attach_current_thread(|env| {
                let result = vibrate_inner(env, &self.vibrator, timings_ms, amplitudes);
                if result.is_err() {
                    env.exception_clear();
                }
                result
            });
        }
    }

    fn resolve_inner(
        env: &mut Env<'_>,
        activity_raw: jobject,
    ) -> JniResult<Option<Global<JObject<'static>>>> {
        // SAFETY: activity_raw is the caller's valid Activity reference;
        // the wrapper does not outlive this attach scope, and only the
        // global ref to the service is retained.
        let activity = unsafe { JObject::from_raw(env, activity_raw) };
        let name = env.new_string("vibrator")?;
        let service = env
            .call_method(
                &activity,
                jni_str!("getSystemService"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                &[JValue::Object(&name)],
            )?
            .l()?;
        if service.is_null() {
            return Ok(None);
        }
        Ok(Some(env.new_global_ref(service)?))
    }

    fn vibrate_inner(
        env: &mut Env<'_>,
        vibrator: &Global<JObject<'static>>,
        timings_ms: &[u64],
        amplitudes: &[i32],
    ) -> JniResult<()> {
        let effect = if timings_ms.len() == 1 {
            let ms = timings_ms[0].min(10_000) as jlong;
            let amp = amplitudes
                .first()
                .map(|a| (*a).clamp(0, 255))
                .unwrap_or(DEFAULT_AMPLITUDE) as jint;
            if ms == 0 || amp == 0 {
                return Ok(());
            }
            env.call_static_method(
                jni_str!("android/os/VibrationEffect"),
                jni_str!("createOneShot"),
                jni_sig!("(JI)Landroid/os/VibrationEffect;"),
                &[JValue::Long(ms), JValue::Int(amp)],
            )?
            .l()?
        } else {
            let (timings, amps) = waveform_arrays(timings_ms, amplitudes);
            if timings.is_empty() {
                return Ok(());
            }
            let timings: Vec<jlong> = timings;
            let amps: Vec<jint> = amps;
            let timings_arr = env.new_long_array(timings.len())?;
            timings_arr.set_region(env, 0, &timings)?;
            let amps_arr = env.new_int_array(amps.len())?;
            amps_arr.set_region(env, 0, &amps)?;
            env.call_static_method(
                jni_str!("android/os/VibrationEffect"),
                jni_str!("createWaveform"),
                jni_sig!("([J[II)Landroid/os/VibrationEffect;"),
                &[
                    JValue::Object(&timings_arr),
                    JValue::Object(&amps_arr),
                    JValue::Int(-1),
                ],
            )?
            .l()?
        };
        if effect.is_null() {
            return Ok(());
        }
        env.call_method(
            vibrator.as_obj(),
            jni_str!("vibrate"),
            jni_sig!("(Landroid/os/VibrationEffect;)V"),
            &[JValue::Object(&effect)],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_mockup_timings() {
        assert_eq!(VibeKind::TickWeak.pattern().0, &[8]);
        assert_eq!(VibeKind::Tick.pattern().0, &[10]);
        assert_eq!(VibeKind::ThudLight.pattern().0, &[14]);
        assert_eq!(VibeKind::Thud.pattern().0, &[20]);
        assert_eq!(VibeKind::ThudQuickRise.pattern().0, &[35, 40, 25]);
        assert_eq!(VibeKind::PayoutTick.pattern().0, &[25, 30, 20]);
        assert_eq!(VibeKind::QuickFall.pattern().0, &[30, 40, 30]);
        for kind in [
            VibeKind::TickWeak,
            VibeKind::Tick,
            VibeKind::TickRepeat,
            VibeKind::ThudLight,
            VibeKind::Thud,
            VibeKind::ThudQuickRise,
            VibeKind::PayoutTick,
            VibeKind::QuickFall,
            VibeKind::Item,
            VibeKind::Launch,
        ] {
            let (timings, amps) = kind.pattern();
            assert_eq!(timings.len(), amps.len(), "{kind:?}");
            assert!(amps.iter().all(|a| (0..=255).contains(a)), "{kind:?}");
            // Off segments carry amplitude 0.
            for (i, amp) in amps.iter().enumerate() {
                if i % 2 == 1 {
                    assert_eq!(*amp, 0, "{kind:?}");
                }
            }
        }
    }

    #[test]
    fn waveform_arrays_prepend_delay_and_clamp() {
        let (timings, amps) = waveform_arrays(&[35, 40, 25], &[255, 0, 200]);
        assert_eq!(timings, vec![0, 35, 40, 25]);
        assert_eq!(amps, vec![0, 255, 0, 200]);

        let (timings, amps) = waveform_arrays(&[10, 20, 10], &[]);
        assert_eq!(timings, vec![0, 10, 20, 10]);
        assert_eq!(amps, vec![0, DEFAULT_AMPLITUDE, 0, DEFAULT_AMPLITUDE]);

        let (_, amps) = waveform_arrays(&[10, 20], &[999, -5]);
        assert_eq!(amps, vec![0, 255, 0]);
    }

    #[test]
    fn waveform_arrays_empty_cases() {
        assert!(waveform_arrays(&[], &[]).0.is_empty());
        assert!(waveform_arrays(&[0, 0], &[200, 0]).0.is_empty());
        assert!(waveform_arrays(&[10, 20], &[0, 0]).0.is_empty());
    }

    #[test]
    fn host_vibrator_is_noop() {
        let vibrator = Vibrator::new();
        assert!(!vibrator.is_initialized());
        // Null pointers are explicitly ignored.
        vibrator.initialize_android(std::ptr::null_mut(), std::ptr::null_mut());
        assert!(!vibrator.is_initialized());
        vibrator.vibrate(VibeKind::Thud);
        vibrator.vibrate_pattern(&[35, 40, 25], &[255, 0, 200]);
        vibrator.vibrate_pattern(&[], &[]);
    }
}
