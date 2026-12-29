//! Renders sounds into an `OfflineAudioContext` and measures them. Nothing is
//! audible. Run with `web-test/run.sh`.

#![cfg_attr(not(target_arch = "wasm32"), allow(unused))]

#[cfg(target_arch = "wasm32")]
mod web {
    use ruanti_audio::*;
    use ruanti_proto::{PlaySound, SoundLocation};
    use ruanti_types::{BS, SoundSpec, Vec3};
    use wasm_bindgen::prelude::*;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{AudioBuffer, OfflineAudioContext};

    const RATE: f32 = 48000.0;

    async fn sleep(ms: i32) {
        let promise = js_sys::Promise::new(&mut |resolve, _| {
            let _ = web_sys::window()
                .unwrap()
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        });
        let _ = JsFuture::from(promise).await;
    }

    #[derive(Clone, Copy)]
    struct Case<'a> {
        data: &'a [u8],
        gain: f32,
        /// Nodes.
        position: Option<Vec3>,
        forward: Vec3,
        master: f32,
        software: bool,
        start_time: f32,
        looped: bool,
    }

    fn base(data: &[u8]) -> Case<'_> {
        Case {
            data,
            gain: 0.3,
            position: None,
            forward: Vec3::Z,
            master: 1.0,
            software: false,
            start_time: 0.0,
            looped: true,
        }
    }

    fn packet(case: &Case) -> PlaySound {
        PlaySound {
            id: 42,
            spec: SoundSpec {
                name: "s".into(),
                gain: case.gain,
                looped: case.looped,
                start_time: case.start_time,
                ..Default::default()
            },
            location: match case.position {
                Some(_) => SoundLocation::Position,
                None => SoundLocation::Local,
            },
            position: case.position.unwrap_or_default() * BS,
            object: 0,
            ephemeral: false,
        }
    }

    /// Per channel root mean square, and what was reported to the server.
    type Rendered = Result<([f32; 2], Vec<i32>), JsValue>;

    async fn render(case: Case<'_>, seconds: f32) -> Rendered {
        let ctx = OfflineAudioContext::new_with_number_of_channels_and_length_and_sample_rate(
            2,
            (seconds * RATE) as u32,
            RATE,
        )?;
        let mut backend = WebAudio::with_context(ctx.clone().into())?;
        if case.software {
            backend.force_software_decoder();
        }
        let mut sounds = SoundManager::new(backend);
        sounds.set_volume(case.master);
        sounds.set_listener(Listener {
            forward: case.forward,
            ..Default::default()
        });
        sounds.add_file("s.ogg", case.data.to_vec());
        sounds.server_play(&packet(&case), None);
        for _ in 0..1000 {
            sounds.step(0.001, |_| None);
            if sounds.backend().sounding() == 1 {
                break;
            }
            sleep(5).await;
        }
        if sounds.backend().sounding() != 1 {
            return Err("sound never started".into());
        }
        let buffer: AudioBuffer = JsFuture::from(ctx.start_rendering()?).await?.dyn_into()?;
        sleep(50).await;
        let mut rms = [0.0; 2];
        for (i, out) in rms.iter_mut().enumerate() {
            let samples = buffer.get_channel_data(i as u32)?;
            let sum: f32 = samples.iter().map(|s| s * s).sum();
            *out = (sum / samples.len() as f32).sqrt();
        }
        let mut reported = Vec::new();
        for _ in 0..30 {
            reported.extend(sounds.step(0.1, |_| None).unwrap_or_default());
        }
        Ok((rms, reported))
    }

    struct Report(String, bool);

    impl Report {
        fn check(&mut self, ok: bool, what: String) {
            self.0 += if ok { "ok   " } else { "FAIL " };
            self.0 += &what;
            self.0.push('\n');
            self.1 &= ok;
        }
        fn near(&mut self, what: &str, got: f32, want: f32) {
            self.check(
                (got - want).abs() <= want.abs() * 0.02 + 1e-5,
                format!("{what}: {got:.5} (expected {want:.5})"),
            );
        }
    }

    /// `mono` and `stereo` are sound files; `odd` are further mono files with
    /// unusual sample rates.
    #[wasm_bindgen]
    pub async fn check(
        mono: Vec<u8>,
        stereo: Vec<u8>,
        odd: Vec<js_sys::Uint8Array>,
    ) -> Result<String, JsValue> {
        let mut r = Report(String::new(), true);
        let at = |x: f32, z: f32| Some(Vec3::new(x, 0.0, z));
        let run = async |case| render(case, 0.5).await.map(|o| o.0);

        let local = run(base(&mono)).await?;
        r.check(local[0] > 0.001, format!("sound comes out: {local:?}"));
        r.near("local is centred", local[0], local[1]);

        let ahead = run(Case {
            position: at(0.0, 3.0),
            ..base(&mono)
        })
        .await?;
        r.near("3 nodes ahead equals local, left", ahead[0], local[0]);
        r.near("3 nodes ahead equals local, right", ahead[1], local[1]);

        let left = run(Case {
            position: at(-3.0, 0.0),
            ..base(&mono)
        })
        .await?;
        r.check(
            left[0] > 100.0 * left[1],
            format!("-X is left when facing +Z: {left:?}"),
        );
        let right = run(Case {
            position: at(3.0, 0.0),
            ..base(&mono)
        })
        .await?;
        r.check(
            right[1] > 100.0 * right[0],
            format!("+X is right: {right:?}"),
        );
        let turned = run(Case {
            position: at(0.0, 3.0),
            forward: Vec3::X,
            ..base(&mono)
        })
        .await?;
        r.check(
            turned[0] > 100.0 * turned[1],
            format!("+Z is left when facing +X: {turned:?}"),
        );

        for d in [6.0, 12.0, 24.0] {
            let far = run(Case {
                position: at(0.0, d),
                ..base(&mono)
            })
            .await?;
            r.near(&format!("{d} nodes"), far[0], ahead[0] * 3.0 / d);
        }
        for d in [0.0, 0.5, 1.0] {
            let near = run(Case {
                position: at(0.0, d),
                ..base(&mono)
            })
            .await?;
            r.near(
                &format!("{d} nodes is clamped like 1"),
                near[0],
                ahead[0] * 3.0,
            );
        }
        // Gain 2 stays at full volume out to 6 nodes.
        let full = run(Case {
            gain: 1.0,
            ..base(&mono)
        })
        .await?;
        for (d, want) in [(1.0, 1.0), (5.0, 1.0), (12.0, 0.5)] {
            let loud = run(Case {
                gain: 2.0,
                position: at(0.0, d),
                ..base(&mono)
            })
            .await?;
            r.near(&format!("gain 2 at {d}"), loud[0], full[0] * want);
        }

        let muted = run(Case {
            master: 0.0,
            ..base(&mono)
        })
        .await?;
        r.check(muted == [0.0, 0.0], format!("muted: {muted:?}"));
        let half = run(Case {
            master: 0.5,
            ..base(&mono)
        })
        .await?;
        r.near("half volume", half[0], local[0] * 0.5);

        let soft = run(Case {
            software: true,
            ..base(&mono)
        })
        .await?;
        r.near("Rust decoder matches the browser", soft[0], local[0]);

        let st = run(base(&stereo)).await?;
        let st_far = run(Case {
            position: at(-24.0, 0.0),
            ..base(&stereo)
        })
        .await?;
        r.check(
            st[0] > 0.001 && st[1] > 0.001,
            format!("stereo plays: {st:?}"),
        );
        r.near(
            "positional stereo is only tripled, left",
            st_far[0],
            st[0] * 3.0,
        );
        r.near(
            "positional stereo is only tripled, right",
            st_far[1],
            st[1] * 3.0,
        );

        let odd: Vec<Vec<u8>> = odd.iter().map(|d| d.to_vec()).collect();
        for (i, data) in odd.iter().enumerate() {
            let native = run(base(data)).await?;
            let soft = run(Case {
                software: true,
                ..base(data)
            })
            .await?;
            r.check(native[0] > 0.0, format!("odd rate {i} plays: {native:?}"));
            r.check(
                (soft[0] / native[0] - 1.0).abs() < 0.1,
                format!("odd rate {i}, Rust decoder: {soft:?}"),
            );
        }

        let once = Case {
            looped: false,
            ..base(&mono)
        };
        let (_, reported) = render(once, 8.0).await?;
        r.check(
            reported == [42],
            format!("finished one-shot is reported: {reported:?}"),
        );
        let (_, reported) = render(base(&mono), 0.5).await?;
        r.check(reported.is_empty(), format!("loop is not: {reported:?}"));

        // A file the decoders cannot read is reported as over.
        let ctx = OfflineAudioContext::new_with_number_of_channels_and_length_and_sample_rate(
            2, 128, RATE,
        )?;
        let mut sounds = SoundManager::new(WebAudio::with_context(ctx.into())?);
        sounds.add_file("s.ogg", b"garbage".to_vec());
        sounds.server_play(&packet(&base(&mono)), None);
        let mut reported = Vec::new();
        for _ in 0..60 {
            reported.extend(sounds.step(0.1, |_| None).unwrap_or_default());
            sleep(5).await;
        }
        r.check(
            reported == [42] && sounds.group("s").is_empty(),
            format!("broken file: reported {reported:?}"),
        );

        // With no budget, decoded audio is dropped once nothing plays it.
        let ctx = OfflineAudioContext::new_with_number_of_channels_and_length_and_sample_rate(
            2, 128, RATE,
        )?;
        let mut backend = WebAudio::with_context(ctx.into())?;
        backend.set_cache_budget(0);
        let mut sounds = SoundManager::new(backend);
        sounds.add_file("s.ogg", mono.clone());
        sounds.server_play(&packet(&base(&mono)), None);
        for _ in 0..100 {
            sounds.step(0.001, |_| None);
            sleep(5).await;
        }
        let while_playing = sounds.backend().cached_bytes();
        sounds.server_stop(42);
        sounds.step(0.001, |_| None);
        let after = sounds.backend().cached_bytes();
        r.check(
            while_playing > 0 && after == 0,
            format!("cache budget: {while_playing} bytes playing, {after} after"),
        );

        r.0 += if r.1 { "ALL PASSED" } else { "SOME FAILED" };
        Ok(r.0)
    }

    /// For the gesture test: a muted live context with one looped sound.
    #[wasm_bindgen]
    pub struct Live(SoundManager<WebAudio>);

    #[wasm_bindgen]
    impl Live {
        #[wasm_bindgen(constructor)]
        pub fn new(data: Vec<u8>) -> Result<Live, JsValue> {
            let mut sounds = SoundManager::new(WebAudio::new()?);
            sounds.set_volume(0.0);
            sounds.add_file("s.ogg", data);
            sounds.play(&SoundSpec {
                name: "s".into(),
                looped: true,
                ..Default::default()
            });
            Ok(Live(sounds))
        }

        /// Returns the number of voices that are running.
        pub fn step(&mut self) -> usize {
            self.0.step(0.016, |_| None);
            self.0.backend().sounding()
        }
    }
}
