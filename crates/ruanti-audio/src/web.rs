//! [`Backend`] on the Web Audio API.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ruanti_types::Vec3;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{
    AudioBuffer, AudioBufferSourceNode, AudioContext, AudioContextState, AudioScheduledSourceNode,
    BaseAudioContext, DistanceModelType, GainNode, PannerNode, PanningModelType,
};

use crate::{
    Backend, Decoded, Decoder, Listener, LruBudget, VoiceId, VoiceStart, mix, start_offset,
    swap_handedness,
};

/// Decoded audio kept for replaying, beyond what is playing.
pub const DEFAULT_CACHE_BYTES: usize = 64 << 20;

/// Samples per channel the Rust decoder produces per frame.
const SOFTWARE_SAMPLES_PER_POLL: usize = 96 * 1024;

thread_local! {
    /// Does nothing. Making a function from a text would be shorter, but pages with a strict
    /// content security policy forbid it.
    static IGNORE: Closure<dyn FnMut(JsValue)> = Closure::new(|_: JsValue| {});
}

enum NativeResult {
    Ready(AudioBuffer),
    Failed,
}

type Inbox = Rc<RefCell<Vec<(u64, String, NativeResult)>>>;

struct Playing {
    source: AudioBufferSourceNode,
    gain: GainNode,
    panner: Option<PannerNode>,
    channels: u32,
    _on_ended: Closure<dyn FnMut()>,
}

impl Playing {
    fn end(self) {
        let scheduled: &AudioScheduledSourceNode = self.source.as_ref();
        scheduled.set_onended(None);
        let _ = scheduled.stop_with_when(0.0);
        let _ = self.source.disconnect();
        let _ = self.gain.disconnect();
        if let Some(p) = &self.panner {
            let _ = p.disconnect();
        }
    }
}

struct Voice {
    name: String,
    start: VoiceStart,
    /// Seconds the voice has waited for the context to run.
    silent: f64,
    ended: Rc<Cell<bool>>,
    playing: Option<Playing>,
}

pub struct WebAudio {
    ctx: BaseAudioContext,
    /// Absent for an offline context.
    live: Option<AudioContext>,
    master: GainNode,
    files: HashMap<String, Vec<u8>>,
    buffers: HashMap<String, AudioBuffer>,
    cache: LruBudget,
    /// Files being decoded by the browser.
    pending: HashSet<String>,
    /// Files for the Rust decoder, the first one in progress.
    software_queue: Vec<String>,
    software: Option<(String, Decoder)>,
    /// Set once the Rust decoder managed a file the browser rejected.
    browser_cannot_decode: bool,
    inbox: Inbox,
    /// Bumped by `clear` so late decodes of old files are dropped.
    generation: u64,
    voices: HashMap<VoiceId, Voice>,
    listener: Vec3,
    paused: bool,
    last_poll: f64,
    gesture: Option<Closure<dyn FnMut()>>,
}

const GESTURES: [&str; 4] = ["pointerdown", "keydown", "touchend", "mousedown"];

impl WebAudio {
    /// Output to the speakers. The context starts on the first click or key press.
    pub fn new() -> Result<Self, JsValue> {
        let live = AudioContext::new()?;
        let mut out = Self::with_context(live.clone().into())?;
        let resume = live.clone();
        let gesture = Closure::<dyn FnMut()>::new(move || {
            if resume.state() != AudioContextState::Running {
                let _ = resume.resume();
            }
        });
        if let Some(window) = web_sys::window() {
            // Capture, so that a game which stops propagation cannot hide the gesture.
            let options = web_sys::AddEventListenerOptions::new();
            options.set_capture(true);
            for event in GESTURES {
                window.add_event_listener_with_callback_and_add_event_listener_options(
                    event,
                    gesture.as_ref().unchecked_ref(),
                    &options,
                )?;
            }
        }
        out.gesture = Some(gesture);
        out.live = Some(live);
        Ok(out)
    }

    /// Output into a given context, such as an `OfflineAudioContext`, which is
    /// taken to be running.
    pub fn with_context(ctx: BaseAudioContext) -> Result<Self, JsValue> {
        let master = ctx.create_gain()?;
        master.connect_with_audio_node(&ctx.destination())?;
        Ok(WebAudio {
            ctx,
            live: None,
            master,
            files: HashMap::new(),
            buffers: HashMap::new(),
            cache: LruBudget::new(DEFAULT_CACHE_BYTES),
            pending: HashSet::new(),
            software_queue: Vec::new(),
            software: None,
            browser_cannot_decode: false,
            inbox: Inbox::default(),
            generation: 0,
            voices: HashMap::new(),
            listener: Vec3::ZERO,
            paused: false,
            last_poll: 0.0,
            gesture: None,
        })
    }

    pub fn set_cache_budget(&mut self, bytes: usize) {
        let mut cache = LruBudget::new(bytes);
        for (name, buffer) in &self.buffers {
            cache.insert(name, byte_size(buffer));
        }
        self.cache = cache;
    }

    /// Use the Rust decoder for everything.
    pub fn force_software_decoder(&mut self) {
        self.browser_cannot_decode = true;
    }

    /// Bytes of decoded audio held in the cache.
    pub fn cached_bytes(&self) -> usize {
        self.cache.used()
    }

    /// Voices whose audio is actually running.
    pub fn sounding(&self) -> usize {
        self.voices.values().filter(|v| v.playing.is_some()).count()
    }

    fn running(&self) -> bool {
        !self.paused
            && self
                .live
                .as_ref()
                .is_none_or(|c| c.state() == AudioContextState::Running)
    }

    /// Make sure `name` is decoded or on its way.
    fn request(&mut self, name: &str) {
        if self.buffers.contains_key(name)
            || self.pending.contains(name)
            || self.software_queue.iter().any(|n| n == name)
            || self.software.as_ref().is_some_and(|(n, _)| n == name)
        {
            return;
        }
        if self.browser_cannot_decode || !self.request_native(name) {
            self.software_queue.push(name.to_owned());
        }
    }

    fn request_native(&mut self, name: &str) -> bool {
        let Some(data) = self.files.get(name) else {
            return false;
        };
        // decodeAudioData takes over the buffer, so it gets a copy.
        let copy = js_sys::Uint8Array::from(data.as_slice()).buffer();
        let generation = self.generation;
        let (inbox, key) = (self.inbox.clone(), name.to_owned());
        let ok = Closure::once_into_js(move |buffer: JsValue| {
            let result = buffer
                .dyn_into()
                .map_or(NativeResult::Failed, NativeResult::Ready);
            inbox.borrow_mut().push((generation, key, result));
        });
        let (inbox, key) = (self.inbox.clone(), name.to_owned());
        let failed = Closure::once_into_js(move || {
            inbox
                .borrow_mut()
                .push((generation, key, NativeResult::Failed));
        });
        // The callback form also works where no promise is returned.
        let started = self
            .ctx
            .decode_audio_data_with_success_callback_and_error_callback(
                &copy,
                ok.unchecked_ref(),
                failed.unchecked_ref(),
            );
        match started {
            Ok(promise) => {
                // The same failure also rejects the promise; take it so that the
                // browser does not report an unhandled rejection.
                if let Some(catch) = js_sys::Reflect::get(&promise, &"catch".into())
                    .ok()
                    .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
                {
                    IGNORE.with(|ignore| {
                        let _ = catch.call1(&promise, ignore.as_ref());
                    });
                }
                self.pending.insert(name.to_owned());
                true
            }
            Err(_) => false,
        }
    }

    fn keep(&mut self, name: String, buffer: AudioBuffer) {
        self.cache.insert(&name, byte_size(&buffer));
        self.buffers.insert(name, buffer);
    }

    fn take_native_results(&mut self, broken: &mut Vec<String>) {
        let results = std::mem::take(&mut *self.inbox.borrow_mut());
        for (generation, name, result) in results {
            if generation != self.generation {
                continue;
            }
            self.pending.remove(&name);
            match result {
                NativeResult::Ready(buffer) if buffer.length() > 0 => self.keep(name, buffer),
                NativeResult::Ready(_) => broken.push(name),
                NativeResult::Failed => self.software_queue.push(name),
            }
        }
    }

    fn run_software_decoder(&mut self, broken: &mut Vec<String>) {
        if self.software.is_none() {
            if self.software_queue.is_empty() {
                return;
            }
            let name = self.software_queue.remove(0);
            match self.files.get(&name).map(|d| Decoder::new(d.clone())) {
                Some(Ok(decoder)) => self.software = Some((name, decoder)),
                Some(Err(e)) => {
                    log::warn!("cannot decode {name}: {e}");
                    broken.push(name);
                    return;
                }
                None => return,
            }
        }
        let Some((name, decoder)) = &mut self.software else {
            return;
        };
        let name = name.clone();
        let outcome = decoder.step(SOFTWARE_SAMPLES_PER_POLL);
        let buffer = match outcome {
            Ok(None) => return,
            Ok(Some(decoded)) => to_buffer(&self.ctx, decoded).map_err(|e| format!("{e:?}")),
            Err(e) => Err(e.to_string()),
        };
        self.software = None;
        match buffer {
            Ok(buffer) => {
                // The browser is only given up on when it failed a good file.
                self.browser_cannot_decode = true;
                self.keep(name, buffer);
            }
            Err(e) => {
                log::warn!("cannot decode {name}: {e}");
                broken.push(name);
            }
        }
    }

    fn launch(&self, voice: &Voice, buffer: &AudioBuffer, offset: f32) -> Result<Playing, JsValue> {
        let source = self.ctx.create_buffer_source()?;
        source.set_buffer(Some(buffer));
        source.set_loop(voice.start.looped);
        source.playback_rate().set_value(voice.start.pitch);
        let gain = self.ctx.create_gain()?;
        source.connect_with_audio_node(&gain)?;
        let channels = buffer.number_of_channels();
        let panner = if voice.start.position.is_some() && channels == 1 {
            let p = self.ctx.create_panner()?;
            p.set_panning_model(PanningModelType::Equalpower);
            p.set_distance_model(DistanceModelType::Inverse);
            p.set_ref_distance(1.0);
            p.set_rolloff_factor(1.0);
            gain.connect_with_audio_node(&p)?;
            p.connect_with_audio_node(&self.master)?;
            Some(p)
        } else {
            gain.connect_with_audio_node(&self.master)?;
            None
        };
        let ended = voice.ended.clone();
        let on_ended = Closure::<dyn FnMut()>::new(move || ended.set(true));
        source
            .unchecked_ref::<AudioScheduledSourceNode>()
            .set_onended(Some(on_ended.as_ref().unchecked_ref()));
        let playing = Playing {
            source,
            gain,
            panner,
            channels,
            _on_ended: on_ended,
        };
        self.apply(&playing, voice.start.gain, voice.start.position);
        playing
            .source
            .start_with_when_and_grain_offset(0.0, f64::from(offset))?;
        Ok(playing)
    }

    fn apply(&self, playing: &Playing, gain: f32, position: Option<Vec3>) {
        let m = mix(gain, position, self.listener, playing.channels);
        let mut gain = m.gain;
        // OpenAL puts a mono sound without a position front and centre, at the
        // same level as a positional one there. An equal-power panner gives each
        // side 1/sqrt(2); a bare mono connection would give both the full signal.
        if position.is_none() && playing.channels == 1 {
            gain *= std::f32::consts::FRAC_1_SQRT_2;
        }
        playing.gain.gain().set_value(gain);
        if let (Some(panner), Some(p)) = (&playing.panner, m.panned_at) {
            let p = swap_handedness(p);
            panner.set_position(f64::from(p.x), f64::from(p.y), f64::from(p.z));
        }
    }
}

impl Backend for WebAudio {
    fn add(&mut self, name: &str, data: Vec<u8>) {
        self.files.insert(name.to_owned(), data);
    }

    fn start(&mut self, id: VoiceId, name: &str, start: &VoiceStart) {
        self.request(name);
        let voice = Voice {
            name: name.to_owned(),
            start: *start,
            silent: 0.0,
            ended: Rc::default(),
            playing: None,
        };
        self.voices.insert(id, voice);
        // A cached sound starts now rather than on the next frame.
        if self.running()
            && let Some(buffer) = self.buffers.get(name).cloned()
            && let Some(voice) = self.voices.get(&id)
        {
            self.cache.touch(name);
            let length = buffer.duration() as f32;
            let playing = start_offset(voice.start.start_time, length, voice.start.looped)
                .and_then(|offset| self.launch(voice, &buffer, offset).ok());
            if let Some(voice) = self.voices.get_mut(&id) {
                match playing {
                    Some(p) => voice.playing = Some(p),
                    None => voice.ended.set(true),
                }
            }
        }
    }

    fn update(&mut self, id: VoiceId, gain: f32, position: Option<Vec3>) {
        let Some(voice) = self.voices.get_mut(&id) else {
            return;
        };
        voice.start.gain = gain;
        voice.start.position = position;
        if let Some(playing) = self.voices[&id].playing.as_ref() {
            self.apply(playing, gain, position);
        }
    }

    fn stop(&mut self, id: VoiceId) {
        if let Some(p) = self.voices.remove(&id).and_then(|v| v.playing) {
            p.end();
        }
    }

    fn poll(&mut self, now: f64, ended: &mut Vec<VoiceId>, broken: &mut Vec<String>) {
        let waited = (now - self.last_poll).max(0.0);
        self.last_poll = now;
        self.take_native_results(broken);
        self.run_software_decoder(broken);
        let running = self.running();

        let ids: Vec<VoiceId> = self.voices.keys().copied().collect();
        for id in ids {
            let Some(voice) = self.voices.get_mut(&id) else {
                continue;
            };
            if voice.ended.get() || broken.contains(&voice.name) {
                ended.push(id);
                self.stop(id);
                continue;
            }
            if voice.playing.is_some() {
                continue;
            }
            if !running {
                voice.silent += waited;
            }
            let Some(buffer) = self.buffers.get(&voice.name).cloned() else {
                // Evicted or lost before this voice could start.
                let name = voice.name.clone();
                self.request(&name);
                continue;
            };
            // Time spent unable to play counts as already played.
            let (length, start) = (buffer.duration() as f32, voice.start);
            let offset = start_offset(start.start_time, length, start.looped).and_then(|o| {
                start_offset(o + voice.silent as f32 * start.pitch, length, start.looped)
            });
            let Some(offset) = offset else {
                ended.push(id);
                self.stop(id);
                continue;
            };
            if !running {
                continue;
            }
            let name = voice.name.clone();
            self.cache.touch(&name);
            match self.launch(&self.voices[&id], &buffer, offset) {
                Ok(p) => {
                    if let Some(voice) = self.voices.get_mut(&id) {
                        voice.playing = Some(p);
                    }
                }
                Err(e) => {
                    log::warn!("cannot play {name}: {e:?}");
                    ended.push(id);
                    self.stop(id);
                }
            }
        }

        for name in broken.iter() {
            self.files.remove(name);
        }
        let in_use: HashSet<&str> = self.voices.values().map(|v| v.name.as_str()).collect();
        for name in self.cache.evict(|n| in_use.contains(n)) {
            self.buffers.remove(&name);
        }
    }

    fn clear(&mut self) {
        for (_, voice) in self.voices.drain() {
            if let Some(p) = voice.playing {
                p.end();
            }
        }
        self.generation += 1;
        self.files.clear();
        self.buffers.clear();
        self.pending.clear();
        self.software_queue.clear();
        self.software = None;
        self.cache.clear();
    }

    fn set_listener(&mut self, l: &Listener) {
        self.listener = l.position;
        let [p, f, u] = [l.position, l.forward, l.up].map(swap_handedness);
        // The setters are older than the AudioParam form and work everywhere.
        let listener = self.ctx.listener();
        listener.set_position(f64::from(p.x), f64::from(p.y), f64::from(p.z));
        listener.set_orientation(
            f64::from(f.x),
            f64::from(f.y),
            f64::from(f.z),
            f64::from(u.x),
            f64::from(u.y),
            f64::from(u.z),
        );
    }

    fn set_master_gain(&mut self, gain: f32) {
        self.master.gain().set_value(gain);
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if let Some(live) = &self.live {
            let _ = if paused {
                live.suspend()
            } else {
                live.resume()
            };
        }
    }
}

impl Drop for WebAudio {
    fn drop(&mut self) {
        self.clear();
        if let (Some(gesture), Some(window)) = (&self.gesture, web_sys::window()) {
            for event in GESTURES {
                let _ = window.remove_event_listener_with_callback_and_bool(
                    event,
                    gesture.as_ref().unchecked_ref(),
                    true,
                );
            }
        }
        if let Some(live) = &self.live {
            let _ = live.close();
        }
    }
}

fn byte_size(buffer: &AudioBuffer) -> usize {
    buffer.length() as usize * buffer.number_of_channels() as usize * 4
}

fn to_buffer(ctx: &BaseAudioContext, decoded: Decoded) -> Result<AudioBuffer, JsValue> {
    let Decoded { rate, mut channels } = decoded;
    let count = channels.len() as u32;
    let frames = channels[0].len() as u32;
    let mut rate = rate as f32;
    let buffer = match ctx.create_buffer(count, frames, rate) {
        Ok(b) => b,
        // Old Safari has no buffers below 22050 Hz: repeat samples.
        Err(e) if rate < 22050.0 => {
            let factor = (22050.0 / rate).ceil() as usize;
            for c in &mut channels {
                *c = c
                    .iter()
                    .flat_map(|&s| std::iter::repeat_n(s, factor))
                    .collect();
            }
            rate *= factor as f32;
            ctx.create_buffer(count, frames * factor as u32, rate)
                .map_err(|_| e)?
        }
        Err(e) => return Err(e),
    };
    for (i, c) in channels.iter().enumerate() {
        buffer.copy_to_channel(c, i as i32)?;
    }
    Ok(buffer)
}
