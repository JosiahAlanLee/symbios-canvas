//! Generated textures (canvas #29): a symbios-texture generator's config, generated on the canvas's pool, whose
//! colour, relief and roughness maps go onto the material of a solid, a plant, a building or a terrain.
//!
//! - A config gives its generator by its `$type` and any of the generator's own fields; the fields it leaves out are
//!   the generator's defaults. A field the generator lacks is refused, as a `$type` the canvas's symbios-texture does
//!   not know is: the crate itself would read the one as nothing and drop the other without a word.
//! - Every config is held to the generator's own envelope before it generates (`ClampToEnvelope`), as the crate asks
//!   of a config from outside.
//! - It generates on the canvas's pool, so the generator's own fan-out stays on the pool's threads, never on every
//!   core of the desktop.
//! - Its maps go on the material as the crate's own material does (`apply_generated_handles`): the albedo under the
//!   node's colour, white when the node gives none, the normal map, and the roughness map under the node's roughness
//!   and metalness. A generator of cards, such as a leaf, is drawn masked by its alpha and from both sides. The
//!   texture repeats `repeat` times along each side of a face.

use bevy::math::Affine2;
use bevy::prelude::*;
use bevy_symbios_texture::{
    ClampToEnvelope, GeneratedHandles, RenderProperties, TextureConfig, TextureMap,
    apply_generated_handles, map_to_images, map_to_images_card,
};
use serde_json::{Map, Value};
use symbios_canvas_protocol::grown::{TextureAt, TextureGiven};
use symbios_canvas_protocol::{Code, Failure};

/// The maps a texture generated on the pool, with how its material draws them.
pub struct Maps {
    map: TextureMap,
    properties: RenderProperties,
}

/// A texture's maps as images of the asset server, with how its material draws them.
pub struct Images {
    handles: GeneratedHandles,
    properties: RenderProperties,
}

/// Holds `config` to its generator's envelope, whatever its generator.
macro_rules! clamp_each {
    ($(($variant:ident, $module:ident, $config_ty:ty, $generator_ty:ty, $kind:ident)),* $(,)?) => {
        /// Holds `config` to its generator's own envelope.
        fn clamp(config: &mut TextureConfig) {
            match config {
                TextureConfig::None => {}
                $(TextureConfig::$variant(inner) => inner.clamp_to_envelope(),)*
            }
        }
    };
}
bevy_symbios_texture::for_each_generator!(clamp_each);

/// The generators the canvas's symbios-texture knows, by their `$type`s.
fn generators() -> Vec<&'static str> {
    TextureConfig::all_defaults()
        .iter()
        .map(TextureConfig::label)
        .collect()
}

/// The config `given` gives, its seed `seed` in place of its own, its fields over its generator's defaults, held to the
/// generator's envelope: an error, in the canvas's words, for a `$type` the canvas does not know or a field its
/// generator lacks.
fn config_of(given: &TextureGiven, seed: Option<u32>) -> Result<TextureConfig, String> {
    let Some(object) = given.config.as_object() else {
        return Err("it is no JSON object".to_owned());
    };
    let Some(kind) = object.get("$type").and_then(Value::as_str) else {
        return Err("it gives no `$type`, the generator's name, as text".to_owned());
    };
    let Some(default) = TextureConfig::all_defaults()
        .into_iter()
        .find(|config| config.label() == kind)
    else {
        return Err(format!(
            "its `$type` is `{kind}`, which this canvas's symbios-texture does not know: it knows {}",
            generators().join(", ")
        ));
    };
    let mut fields: Map<String, Value> = match serde_json::to_value(&default) {
        Ok(Value::Object(fields)) => fields,
        _ => return Err(format!("the generator `{kind}` has no fields to give")),
    };
    for (field, value) in object {
        if !fields.contains_key(field) {
            let known: Vec<&str> = fields
                .keys()
                .filter(|key| *key != "$type")
                .map(String::as_str)
                .collect();
            return Err(format!(
                "it gives `{field}`, which the generator `{kind}` lacks: it takes {}",
                known.join(", ")
            ));
        }
        fields.insert(field.clone(), value.clone());
    }
    if let Some(seed) = seed {
        if !fields.contains_key("seed") {
            return Err(format!("the generator `{kind}` takes no `seed`"));
        }
        fields.insert("seed".to_owned(), seed.into());
    }
    let mut config: TextureConfig =
        serde_json::from_value(Value::Object(fields)).map_err(|error| error.to_string())?;
    clamp(&mut config);
    Ok(config)
}

/// Checks the texture `given`, at `place`, as it is put: its config reads as its generator's, and its `seed`, when it
/// gives one, goes to a generator that takes one.
pub fn check(given: &TextureGiven, place: &str) -> Result<(), Failure> {
    let seed = given.seed.as_ref().map(|_| 0);
    config_of(given, seed).map(|_| ()).map_err(|why| {
        Failure::new(
            Code::BadContent,
            format!("`{place}.config` does not read as a symbios-texture config: {why}"),
            "give `$type`, a generator's name, and any of its fields, as symbios-texture writes them; \
             `canvas kinds` names where the generators are listed",
        )
    })
}

/// Generates the texture `given`, as `at` reads its numbers: its maps, `at.size` pixels a side. Run on the pool, whose
/// threads the generator's own fan-out stays on.
pub fn grow(given: &TextureGiven, at: &TextureAt) -> Result<Maps, String> {
    let config = config_of(given, at.seed)?;
    let properties = config.render_properties();
    let map = config
        .generate_sync(at.size, at.size)
        .ok_or_else(|| "the config generates nothing".to_owned())?
        .map_err(|error| format!("the generator refused it: {error}"))?;
    Ok(Maps { map, properties })
}

/// Makes the images of `maps`, on the main thread: a card's clamped at its edges, a surface's repeating.
pub fn images(world: &mut World, maps: Maps) -> Images {
    let mut images = world.resource_mut::<Assets<Image>>();
    let handles = if maps.properties.is_card {
        map_to_images_card(maps.map, &mut images)
    } else {
        map_to_images(maps.map, &mut images)
    };
    Images {
        handles,
        properties: maps.properties,
    }
}

/// Puts the texture's `images` on `material`, repeating `repeat` times along each side of a face: its maps, drawn as
/// its generator's material draws them.
pub fn dress(material: &mut StandardMaterial, images: &Images, repeat: f64) {
    apply_generated_handles(material, &images.handles);
    let properties = images.properties;
    material.alpha_mode = properties.alpha_mode;
    if properties.double_sided {
        material.double_sided = true;
        material.cull_mode = None;
    }
    material.uv_transform = Affine2::from_scale(Vec2::splat(repeat as f32));
}
