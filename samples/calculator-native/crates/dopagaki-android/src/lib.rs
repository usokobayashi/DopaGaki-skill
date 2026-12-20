//! Thin Android layer: `android_main` on NativeActivity (via the
//! `android-activity` crate), an EGL / OpenGL ES 3 surface, and the loop
//! that ties touch input → calculator core / fx state → batched drawing.
//!
//! Rendering choice (phase 1 decision, recorded in the project README):
//! NativeActivity + OpenGL ES 3 drawing flat 2D shapes, stroke-font text
//! and pooled particles in a single draw call per frame — no UI toolkit,
//! no shader-compiler stack. The frame loop reuses one vertex batch and
//! allocates nothing after warmup.
//!
//! Phase 3 wires AAudio synth sound, JNI `VibrationEffect` vibration and
//! SOUND-toggle persistence (a one-byte file in the internal data path).

mod app;
mod audio;
mod calc;
mod font;
mod gl;
mod vibration;

pub use calc::{CalcEvent, CalcState};

#[cfg(target_os = "android")]
use std::time::{Duration, Instant};

#[cfg(target_os = "android")]
use android_activity::input::{InputEvent, MotionAction};
#[cfg(target_os = "android")]
use android_activity::{AndroidApp, InputStatus, MainEvent, PollEvent};

#[cfg(target_os = "android")]
use app::{App, Layout};
#[cfg(target_os = "android")]
use gl::{Batch, Renderer};

/// Smoke entry kept from phase 1: proves the core and fx crates link into
/// the Android cdylib. Returns 1 when the exact decimal core answers the
/// canonical case correctly.
#[no_mangle]
pub extern "C" fn dopagaki_phase1_selfcheck() -> i32 {
    let fx = dopagaki_fx::FxState::new();
    let _ = fx.pitch_stage;
    match dopagaki_core::evaluate("0.1+0.2") {
        Ok(out) if out.value == "0.3" => 1,
        _ => 0,
    }
}

#[cfg(target_os = "android")]
struct PointerTracker {
    active_id: Option<i32>,
}

#[cfg(target_os = "android")]
impl PointerTracker {
    fn handle(
        &mut self,
        ev: &android_activity::input::MotionEvent<'_>,
        state: &mut App,
        renderer: &Renderer,
        layout: &Layout,
    ) {
        match ev.action() {
            MotionAction::Down | MotionAction::PointerDown => {
                if self.active_id.is_none() {
                    if let Some(p) = ev.pointers().next() {
                        self.active_id = Some(p.pointer_id());
                        let (x, y) = renderer.to_units(p.x(), p.y());
                        state.on_touch_down(x, y, layout);
                    }
                }
            }
            MotionAction::Move => {
                if let Some(id) = self.active_id {
                    for p in ev.pointers() {
                        if p.pointer_id() == id {
                            let (x, _y) = renderer.to_units(p.x(), p.y());
                            state.on_touch_move(x, _y);
                        }
                    }
                }
            }
            MotionAction::Up | MotionAction::PointerUp => {
                if let Some(p) = ev.pointers().nth(ev.pointer_index()) {
                    if Some(p.pointer_id()) == self.active_id {
                        self.active_id = None;
                        state.on_touch_up();
                    }
                }
            }
            MotionAction::Cancel => {
                self.active_id = None;
                state.on_touch_up();
            }
            _ => {}
        }
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: AndroidApp) {
    let mut state = App::new();
    // SOUND persistence: one byte in the app-private internal data path.
    let sound_file = app
        .internal_data_path()
        .map(|dir| dir.join("dopagaki.soundOn"));
    let sound_on = sound_file
        .as_ref()
        .and_then(|path| std::fs::read(path).ok())
        .map(|bytes| bytes.first().copied() != Some(b'0'))
        .unwrap_or(true);
    state.initialize_android(app.vm_as_ptr(), app.activity_as_ptr(), sound_on);
    let mut renderer: Option<Renderer> = None;
    let mut batch = Batch::new();
    let mut tracker = PointerTracker { active_id: None };
    let mut last = Instant::now();
    let mut exit = false;
    // Layout is computed once per surface size, not per frame.
    let mut layout: Option<Layout> = None;

    while !exit {
        // Animating: poll briefly and render every iteration. Static
        // screen: block until input or a window event (with a long
        // fallback timeout) and render nothing in between.
        let timeout = if renderer.is_some() && state.needs_frame() {
            Some(Duration::from_millis(10))
        } else {
            Some(Duration::from_millis(1000))
        };

        app.poll_events(timeout, |poll| match poll {
            PollEvent::Main(MainEvent::Destroy) => exit = true,
            PollEvent::Main(MainEvent::TerminateWindow { .. }) => {
                renderer = None;
            }
            PollEvent::Main(MainEvent::InputAvailable) => {
                if let (Some(r), Some(layout)) = (renderer.as_ref(), layout.as_ref()) {
                    if let Ok(mut iter) = app.input_events_iter() {
                        while iter.next(|iev| {
                            if let InputEvent::MotionEvent(motion) = iev {
                                tracker.handle(motion, &mut state, r, layout);
                            }
                            InputStatus::Handled
                        }) {}
                    }
                }
            }
            // Resize, redraw requests, focus, resume...: redraw once.
            PollEvent::Main(_) => state.mark_dirty(),
            _ => {}
        });
        if exit {
            break;
        }

        // (Re)create the renderer when a window appears; drop it when the
        // window goes away.
        match (renderer.is_none(), app.native_window()) {
            (true, Some(window)) => {
                let raw = window.ptr().as_ptr() as *mut std::ffi::c_void;
                // The ANativeWindow stays owned by the app; the surface
                // is only used while this renderer is alive, and the
                // renderer is dropped on TerminateWindow before the
                // window goes away.
                renderer = Renderer::new(raw);
                layout = None;
                state.mark_dirty();
            }
            (false, None) => renderer = None,
            _ => {}
        }

        // SOUND toggled by input: persist it even when no frame follows.
        if state.sound_dirty {
            state.sound_dirty = false;
            if let Some(path) = &sound_file {
                let _ = std::fs::write(path, if state.sound_on { b"1" } else { b"0" });
            }
        }

        match renderer.as_mut() {
            Some(r) if state.needs_frame() => {
                let now = Instant::now();
                let dt = (now - last).as_secs_f32().min(0.05);
                last = now;
                if r.sync_size() || layout.is_none() {
                    layout = Some(Layout::compute(r.units_w, r.units_h));
                }
                if let Some(l) = layout.as_ref() {
                    state.update(dt, l);
                    batch.clear();
                    state.draw(&mut batch, l);
                    if r.frame(&batch, App::background()) {
                        state.frame_presented();
                    } else {
                        renderer = None;
                    }
                }
            }
            // Nothing to draw: keep the clock fresh so the next animation
            // starts from a small dt instead of the idle gap.
            _ => last = Instant::now(),
        }
    }
}
