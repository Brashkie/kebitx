//! What is seen wrong, repaired in a pack made for it: each repair leaves the rest of its file as
//! it was, the same checks find nothing any more, and all of it can be undone.

use kebitx_core::codec::png::{self, Rgba};
use kebitx_core::graphics;
use kebitx_core::json::{locate, Step};
use kebitx_core::manifest::pack_at;
use kebitx_core::vanilla::VanillaCatalog;
use kebitx_repair::looks::looks;
use kebitx_repair::{apply, plan, restore, Change, Fix};
use std::fs;
use std::path::{Path, PathBuf};

const MODELS: &str = r#"{
    // written by hand, and it stays so
    "format_version": "1.12.0",
    "minecraft:geometry": [
        {
            "description": { "identifier": "geometry.fights", "texture_width": 32, "texture_height": 32 },
            "bones": [ { "name": "b", "cubes": [
                { "origin": [0, 0, 0], "size": [8, 8, 8], "uv": [0, 0] },
                { "origin": [2, 2, 0], "size": [2, 2, 2], "uv": [0, 16] },
                { "origin": [20, 2, 0], "size": [2, 2, 2], "inflate": 0.5, "uv": [0, 16] }
            ] } ]
        },
        {
            "description": { "identifier": "geometry.past", "texture_width": 32, "texture_height": 32 },
            "bones": [ { "name": "b", "cubes": [ { "origin": [0, 0, 0], "size": [8, 8, 8], "uv": [2, 0] } ] } ]
        },
        {
            "description": { "identifier": "geometry.far", "texture_width": 32, "texture_height": 32 },
            "bones": [ { "name": "b", "cubes": [ { "origin": [0, 0, 0], "size": [8, 8, 8], "uv": [30, 0] } ] } ]
        },
        {
            "description": { "identifier": "geometry.wide", "texture_width": 32, "texture_height": 64 },
            "bones": [ { "name": "b", "cubes": [
                { "origin": [0, 0, 0], "size": [-4, 4, 4], "uv": [0, 0], },
                { "origin": [9, 9, 9], "size": [-4, -4, -4], "uv": [0, 0] }
            ] } ]
        }
    ]
}
"#;

const ENTITY: &str = r#"{"format_version": "1.10.0", "minecraft:client_entity": {"description": {
    "identifier": "t:NAME", "materials": {"default": "entity"}, "textures": {"default": "textures/skin"},
    "geometry": {"default": "geometry.NAME"}, "render_controllers": ["controller.render.t"]}}}"#;

/// Two colours, so that faces that fight can be told apart.
fn skin() -> Vec<u8> {
    let mut p = Rgba::new(32, 32);
    for (i, px) in p.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let c = if i < 16 * 32 {
            [250, 0, 0]
        } else {
            [0, 0, 250]
        };
        *px = [c[0], c[1], c[2], 255];
    }
    png::encode(&p)
}

fn made(test: &str) -> PathBuf {
    let root = std::env::temp_dir()
        .join(format!("kebitx-looks-{test}-{}", std::process::id()))
        .join("rp");
    let _ = fs::remove_dir_all(root.parent().unwrap());
    let write = |rel: &str, bytes: &[u8]| {
        let to = root.join(rel);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(to, bytes).unwrap();
    };
    write(
        "manifest.json",
        br#"{"format_version": 2, "header": {"name": "rp", "uuid": "66666666-0000-0000-0000-0000000000a1", "version": [1,0,0]},
            "modules": [{"type": "resources", "uuid": "66666666-0000-0000-0000-0000000000a2", "version": [1,0,0]}]}"#,
    );
    write(
        "render_controllers/t.json",
        br#"{"format_version": "1.8.0", "render_controllers": {"controller.render.t": {"geometry": "Geometry.default",
            "materials": [{"*": "Material.default"}], "textures": ["Texture.default"]}}}"#,
    );
    write("models/entity/all.geo.json", MODELS.as_bytes());
    for name in ["fights", "past", "far", "wide"] {
        let entity = ENTITY.replace("NAME", name);
        write(&format!("entity/{name}.json"), entity.as_bytes());
    }
    write("textures/skin.png", &skin());
    write("textures/blocks/lava.png", &skin());
    write(
        "textures/flipbook_textures.json",
        br#"[ {"flipbook_texture": "textures/blocks/lava", "atlas_tile": "lava", "frames": [0, 0, 5, 1]} ]"#,
    );
    write("pack_icon.png", &png::encode(&Rgba::new(600, 300)));
    root
}

fn kinds(root: &Path) -> Vec<String> {
    let all = looks(root, &VanillaCatalog::empty(), None);
    let mut out: Vec<String> = all.repairs.into_iter().map(|r| r.key).collect();
    out.sort();
    out
}

#[test]
fn what_is_seen_wrong_is_repaired_and_the_rest_of_the_file_stays() {
    let root = made("all");
    let catalog = VanillaCatalog::empty();
    let file = "rp/models/entity/all.geo.json";
    // `far` has most of its faces past the image: what it meant to show is not known
    assert_eq!(
        kinds(&root),
        [
            format!("fight:{file}:geometry.fights"),
            "frames:textures/blocks/lava:textures/blocks/lava".into(),
            "icon:rp:".into(),
            format!("inverted:{file}:geometry.wide"),
            format!("outside:{file}:geometry.past"),
            "stretched:textures/skin:geometry.wide".into(),
        ]
    );
    let p = plan(&root, &catalog, &[Fix::Looks]);
    assert!(p
        .changes
        .iter()
        .all(|c| matches!(c, Change::Rewrite { .. })));
    let before = fs::read(root.join("models/entity/all.geo.json")).unwrap();
    let done = apply(&root, &p, &catalog).unwrap();
    assert!(done.kept, "{done:?}");
    assert!(done.after.looks_wrong < done.before.looks_wrong);

    let text = fs::read_to_string(root.join("models/entity/all.geo.json")).unwrap();
    assert!(text.contains("// written by hand, and it stays so"));
    assert!(
        text.contains(
            r#"{ "origin": [2, 2, 0], "size": [2, 2, 2], "inflate": 0.01, "uv": [0, 16] }"#
        ),
        "the detail goes in front: {text}"
    );
    assert!(
        text.contains(r#""inflate": 0.5, "uv": [0, 16] }"#),
        "and what did not fight stays"
    );
    assert!(
        text.contains(r#"{ "origin": [-4, 0, 0], "size": [4, 4, 4], "uv": [0, 0], }"#),
        "{text}"
    );
    assert!(
        text.contains(r#""size": [-4, -4, -4]"#),
        "an outline is not a defect"
    );
    assert!(text.contains(r#""geometry.wide", "texture_width": 32, "texture_height": 32 }"#));
    // the same untouched lines, one by one
    let lines = |t: &str| t.lines().map(str::to_string).collect::<Vec<_>>();
    let (was, is) = (lines(MODELS), lines(&text));
    assert_eq!(was.len(), is.len());
    assert_eq!(was.iter().zip(&is).filter(|(a, b)| a != b).count(), 4);

    let book = fs::read_to_string(root.join("textures/flipbook_textures.json")).unwrap();
    assert!(
        book.contains(r#""atlas_tile": "lava", "frames": [0, 0]"#),
        "{book}"
    );
    let icon = png::decode(&fs::read(root.join("pack_icon.png")).unwrap()).unwrap();
    assert_eq!((icon.width, icon.height), (256, 128));

    // only what could not be repaired is left
    let left = graphics::check(&[pack_at(&root)], &catalog).issues;
    let left: Vec<_> = left.iter().filter(|i| !i.is_info()).collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(kinds(&root).is_empty());

    restore(&done.backup).unwrap();
    assert_eq!(
        fs::read(root.join("models/entity/all.geo.json")).unwrap(),
        before
    );
    fs::remove_dir_all(root.parent().unwrap()).unwrap();
}

#[test]
fn one_repair_can_be_chosen_among_all() {
    let root = made("one");
    let key = "outside:rp/models/entity/all.geo.json:geometry.past".to_string();
    let one = looks(
        &root,
        &VanillaCatalog::empty(),
        Some(std::slice::from_ref(&key)),
    );
    assert_eq!(one.repairs.len(), 1);
    assert_eq!(one.repairs[0].key, key);
    assert_eq!(one.files.len(), 1);
    let text = String::from_utf8(one.files.values().next().unwrap().clone()).unwrap();
    // its back went from 26 to 34 of 32: it ends at 32 now
    assert!(
        text.contains(r#""south": {"uv": [26, 8], "uv_size": [6, 8]}"#),
        "{text}"
    );
    assert!(
        text.contains(r#""size": [-4, 4, 4]"#),
        "nothing else was touched"
    );
    assert!(
        looks(&root, &VanillaCatalog::empty(), Some(&["none".into()]))
            .files
            .is_empty()
    );
    // a file that changed since it was looked at is not written over
    let changes = one.changes();
    let model = root.join("models/entity/all.geo.json");
    fs::write(&model, MODELS.replace("by hand", "again")).unwrap();
    let p = kebitx_repair::Plan { changes };
    assert!(apply(&root, &p, &VanillaCatalog::empty()).is_err());
    assert!(fs::read_to_string(&model)
        .unwrap()
        .contains("written again"));
    fs::remove_dir_all(root.parent().unwrap()).unwrap();
}

#[test]
fn a_value_is_found_where_it_is_written() {
    let text = r#"{ "a": [1, /* two */ {"b": "}", "c" : -2.5 , "c": 3,}], "d": null }"#;
    let at = |way: &[Step]| locate(text, way).map(|r| &text[r]);
    assert_eq!(
        at(&["a".into(), 1.into(), "c".into()]),
        Some("3"),
        "the last counts"
    );
    assert_eq!(at(&["a".into(), 0.into()]), Some("1"));
    assert_eq!(at(&["d".into()]), Some("null"));
    assert_eq!(at(&[]), Some(text));
    for none in [
        vec!["a".into(), 2.into()],
        vec!["e".into()],
        vec![0.into()],
        vec!["d".into(), "x".into()],
    ] {
        assert_eq!(at(&none), None, "{none:?}");
    }
    for bad in ["", "{", "[1", "{\"a\"", "{\"a\":", "[,]"] {
        assert_eq!(locate(bad, &["a".into()]), None, "{bad}");
        assert_eq!(locate(bad, &[3.into()]), None, "{bad}");
    }
}
