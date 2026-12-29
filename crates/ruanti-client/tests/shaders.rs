//! The shaders, translated the way the browser build does it: WESL to WGSL for every variant
//! that a pipeline asks for, a check of the result, and the step to the GLSL of WebGL 2.
//! A mistake in a shader would otherwise only show in a browser, as a missing picture.
use naga::back::glsl;
use naga::valid::{Capabilities, ValidationFlags, Validator};
use std::borrow::Cow;
use wesl::CompileOptions;
use wesl::resolver::VirtualResolver;
use wesl::syntax::{ModulePath, PathOrigin};

/// Returns the GLSL of the vertex and the fragment stage.
fn translate(name: &str, source: &str, defs: &[&str]) -> [String; 2] {
    let path = ModulePath { origin: PathOrigin::Absolute, components: vec![name.to_owned()] };
    let mut resolver = VirtualResolver::new();
    resolver.add_module(path.clone(), Cow::Borrowed(source));
    // The options of Bevy's shader cache.
    let mut options =
        CompileOptions { imports: true, condcomp: true, visibility: false, ..Default::default() };
    for def in defs {
        options.features.flags.insert((*def).to_owned(), true.into());
    }
    let what = format!("{name} with {defs:?}");
    let wgsl = wesl::compile(&path, &options, &resolver)
        .unwrap_or_else(|e| panic!("{what}: {e}"))
        .to_string();
    let module = naga::front::wgsl::parse_str(&wgsl)
        .unwrap_or_else(|e| panic!("{what}:\n{}", e.emit_to_string(&wgsl)));
    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{what}:\n{}", e.emit_to_string(&wgsl)));
    [(naga::ShaderStage::Vertex, "vertex"), (naga::ShaderStage::Fragment, "fragment")].map(
        |(shader_stage, entry)| {
            let options = glsl::Options {
                version: glsl::Version::Embedded { version: 300, is_webgl: true },
                ..Default::default()
            };
            let pipeline =
                glsl::PipelineOptions { shader_stage, entry_point: entry.to_owned(), multiview: None };
            let mut text = String::new();
            let policies = naga::proc::BoundsCheckPolicies::default();
            glsl::Writer::new(&mut text, &module, &info, &options, &pipeline, policies)
                .and_then(|mut writer| writer.write())
                .unwrap_or_else(|e| panic!("{what}, {entry}: {e}"));
            text
        },
    )
}

#[test]
fn node_shader_translates_in_every_variant() {
    let source = include_str!("../src/app/render/nodes.wesl");
    for alpha in [None, Some("DISCARD_HALF"), Some("DISCARD_ZERO")] {
        for crack in [None, Some("CRACK")] {
            let defs: Vec<&str> = alpha.into_iter().chain(crack).collect();
            let [_, fragment] = translate("nodes.wesl", source, &defs);
            assert_eq!(fragment.contains("discard"), alpha.is_some(), "{defs:?}");
        }
    }
}

#[test]
fn layer_shader_translates() {
    translate("ui.wesl", include_str!("../src/app/render/ui.wesl"), &[]);
}

#[test]
fn present_shader_translates() {
    let source = include_str!("../src/app/render/present.wesl");
    let [_, plain] = translate("present.wesl", source, &[]);
    let [_, decoding] = translate("present.wesl", source, &["DECODE_SRGB"]);
    assert!(!plain.contains("pow("));
    assert!(decoding.contains("pow("));
}

#[test]
fn effect_shader_translates_in_every_variant() {
    let source = include_str!("../src/app/render/fx.wesl");
    let [_, blended] = translate("fx.wesl", source, &[]);
    let [_, clipped] = translate("fx.wesl", source, &["CLIP"]);
    assert!(!blended.contains("discard"));
    assert!(clipped.contains("discard"));
}

#[test]
fn model_shader_translates_in_every_variant() {
    let source = include_str!("../src/app/render/models.wesl");
    for tiles in [None, Some("TILES")] {
        for alpha in [None, Some("DISCARD_HALF"), Some("DISCARD_ZERO")] {
            let defs: Vec<&str> = tiles.into_iter().chain(alpha).collect();
            let [vertex, fragment] = translate("models.wesl", source, &defs);
            assert_eq!(fragment.contains("discard"), alpha.is_some(), "{defs:?}");
            // Only meshes with one image follow bones.
            assert_eq!(vertex.contains("joints"), tiles.is_none(), "{defs:?}");
            assert_eq!(fragment.contains("sampler2DArray"), tiles.is_some(), "{defs:?}");
        }
    }
}

#[test]
fn grade_shader_translates() {
    translate("grade.wesl", include_str!("../src/app/render/grade.wesl"), &[]);
}
