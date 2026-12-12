//! M92-01 scene contract benchmark: load, typed compile, hierarchy propagation and extraction.

#[path = "support/wp0_alloc.rs"]
mod wp0_alloc;

use engine::host::scene_extract::extract_serialized_scene_3d;
use rustlua_ecs::spatial_transform::{LocalTransform, SceneEntityId, propagate_all};
use rustlua_math::math3d::Vec3;
use rustlua_scene::scene::Scene;
use rustlua_scene::typed_scene::TypedScene;
use std::time::Instant;

const COUNTS: [usize; 3] = [1_000, 10_000, 100_000];

#[derive(Clone, Copy)]
struct Sample {
    micros: u128,
    allocs: u64,
    bytes: u64,
}

fn main() {
    engine::host::scene_codecs::install();
    println!("{{\"benchmark\":\"m92-scene-contract-v1\",\"samples\":[");
    for (count_index, count) in COUNTS.into_iter().enumerate() {
        let scene = build_scene(count);
        let text = scene.to_text();
        let typed = TypedScene::compile_v2(&scene).expect("synthetic scene compiles");
        let (locals, parents) = transform_inputs(count);
        let repetitions = if count == 100_000 { 3 } else { 7 };

        let parse = measure(repetitions, || {
            let parsed = Scene::from_text(&text).expect("serialized scene parses");
            std::hint::black_box(parsed.entities.len());
        });
        let compile = measure(repetitions, || {
            let compiled = TypedScene::compile_v2(&scene).expect("typed scene compiles");
            std::hint::black_box(compiled.entities.len());
        });
        let propagation = measure(repetitions, || {
            let globals = propagate_all(&locals, &parents, locals.keys().copied())
                .expect("hierarchy propagates");
            std::hint::black_box(globals.len());
        });
        let extraction = measure(repetitions, || {
            let extracted = extract_serialized_scene_3d(&scene);
            assert!(
                extracted.diagnostics.is_empty(),
                "synthetic scene diagnostics"
            );
            std::hint::black_box(extracted.entities.len());
        });

        let comma = if count_index + 1 == COUNTS.len() {
            ""
        } else {
            ","
        };
        println!(
            "{{\"entities\":{count},\"repetitions\":{repetitions},\"serialized_bytes\":{},\"typed_components\":{},\"parse\":{},\"typed_compile\":{},\"propagation\":{},\"extract_3d\":{{\"p50_us\":{},\"p95_us\":{},\"alloc_count_p50\":{},\"alloc_bytes_p50\":{}}}}}{comma}",
            text.len(),
            typed
                .entities
                .iter()
                .map(|entity| entity.components.len())
                .sum::<usize>(),
            json_stats(&parse),
            json_stats(&compile),
            json_stats(&propagation),
            percentile(&extraction, 50),
            percentile(&extraction, 95),
            median_allocs(&extraction),
            median_bytes(&extraction),
        );
    }
    println!("]}}");
}

fn build_scene(count: usize) -> Scene {
    let mut scene = Scene::new(format!("m92-{count}"));
    let root = SceneEntityId(1);
    for index in 0..count {
        let id = SceneEntityId(index as u64 + 1);
        let parent = (id != root).then_some(root);
        scene
            .add_entity(id, format!("Entity{index}"), parent)
            .expect("unique ids");
        let entity = scene.entities.get_mut(&id).expect("entity inserted");
        entity.components.insert(
            "Transform".to_owned(),
            format!(
                "position={},0,0;rotation=0,0,0,1;scale=1,1,1",
                index as f32 * 0.01
            ),
        );
        entity.components.insert(
            "MeshRenderer".to_owned(),
            "mesh=__ground_plane__".to_owned(),
        );
    }
    scene
}

fn transform_inputs(
    count: usize,
) -> (
    std::collections::BTreeMap<SceneEntityId, LocalTransform>,
    std::collections::BTreeMap<SceneEntityId, SceneEntityId>,
) {
    let root = SceneEntityId(1);
    let locals = (0..count)
        .map(|index| {
            (
                SceneEntityId(index as u64 + 1),
                LocalTransform {
                    translation: Vec3::new(index as f32 * 0.01, 0.0, 0.0),
                    ..LocalTransform::identity()
                },
            )
        })
        .collect();
    let parents = (1..count)
        .map(|index| (SceneEntityId(index as u64 + 1), root))
        .collect();
    (locals, parents)
}

fn measure(repetitions: usize, mut run: impl FnMut()) -> Vec<Sample> {
    let mut samples = Vec::with_capacity(repetitions);
    for _ in 0..repetitions {
        wp0_alloc::reset_window();
        let started = Instant::now();
        run();
        samples.push(Sample {
            micros: started.elapsed().as_micros(),
            allocs: wp0_alloc::window_count(),
            bytes: wp0_alloc::window_bytes(),
        });
    }
    samples.sort_by_key(|sample| sample.micros);
    samples
}

fn percentile(samples: &[Sample], percent: usize) -> u128 {
    let index = (samples.len() * percent).div_ceil(100).saturating_sub(1);
    samples[index].micros
}

fn median_allocs(samples: &[Sample]) -> u64 {
    median(samples.iter().map(|sample| sample.allocs).collect())
}

fn median_bytes(samples: &[Sample]) -> u64 {
    median(samples.iter().map(|sample| sample.bytes).collect())
}

fn median(mut values: Vec<u64>) -> u64 {
    values.sort_unstable();
    values[values.len() / 2]
}

fn json_stats(samples: &[Sample]) -> String {
    format!(
        "{{\"p50_us\":{},\"p95_us\":{},\"alloc_count_p50\":{},\"alloc_bytes_p50\":{}}}",
        percentile(samples, 50),
        percentile(samples, 95),
        median_allocs(samples),
        median_bytes(samples),
    )
}
