//! An add-on of two packs, made for it: what goes from one to the other, and what does not.

use kebitx_core::connect::{check, together, Loose};
use kebitx_core::manifest::pack_at;
use kebitx_core::vanilla::VanillaCatalog;
use std::fs;
use std::path::PathBuf;

const BP: &str = "77777777-0000-0000-0000-0000000000b1";
const RP: &str = "77777777-0000-0000-0000-0000000000a1";

struct AddOn(PathBuf);

impl AddOn {
    fn new(name: &str) -> AddOn {
        let root =
            std::env::temp_dir().join(format!("kebitx-connect-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let a = AddOn(root);
        let manifest = |name: &str, kind: &str, id: &str, needs: &str, asks: &str| {
            format!(
                r#"{{"format_version": 2, "header": {{"name": "{name}", "uuid": "{id}", "version": [1, 2, 0]}},
                "modules": [{{"type": "{kind}", "uuid": "{}", "version": [1, 0, 0]}}],
                "dependencies": [{{"uuid": "{needs}", "version": {asks}}}, {{"module_name": "@minecraft/server", "version": "1.0.0"}}]}}"#,
                id.replace("7777-0000", "7777-1111")
            )
        };
        a.put(
            "behavior_packs/bp/manifest.json",
            &manifest("bp", "data", BP, RP, "[1, 2, 0]"),
        );
        a.put(
            "resource_packs/rp/manifest.json",
            &manifest("rp", "resources", RP, BP, "[1, 1, 0]"),
        );
        a
    }

    fn put(&self, rel: &str, text: &str) {
        let to = self.0.join(rel);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(to, text).unwrap();
    }

    /// As whoever opens one of the two.
    fn found(&self, pack: &str) -> Vec<(Loose, String, String)> {
        let c = check(&[pack_at(&self.0.join(pack))], &VanillaCatalog::empty());
        assert!(c.is_whole(), "{c:?}");
        let each = c.loose.into_iter();
        each.map(|l| (l.kind, l.owner, l.wants)).collect()
    }
}

impl Drop for AddOn {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn thing(top: &str, id: &str, components: &str) -> String {
    format!(
        r#"{{"minecraft:{top}": {{"description": {{"identifier": "{id}"}}, "components": {components}}}}}"#
    )
}

#[test]
fn an_add_on_that_fits_together_has_nothing_loose_from_either_side() {
    let a = AddOn::new("fits");
    a.put(
        "behavior_packs/bp/entities/bear.json",
        &thing("entity", "t:Bear", "{}"),
    );
    a.put(
        "resource_packs/rp/entity/bear.json",
        &thing("client_entity", "t:bear", "{}"),
    );
    // the three ways there have been to write an icon
    a.put(
        "behavior_packs/bp/items/a.json",
        &thing("item", "t:a", r#"{"minecraft:icon": "t_a"}"#),
    );
    a.put(
        "behavior_packs/bp/items/b.json",
        &thing("item", "t:b", r#"{"minecraft:icon": {"texture": "t_a"}}"#),
    );
    a.put(
        "behavior_packs/bp/items/c.json",
        &thing(
            "item",
            "t:c",
            r#"{"minecraft:icon": {"textures": {"default": "t_a"}}}"#,
        ),
    );
    a.put(
        "resource_packs/rp/textures/item_texture.json",
        r#"{"texture_data": {"t_a": {"textures": "textures/a"}}}"#,
    );
    let block = r#"{"minecraft:geometry": {"identifier": "geometry.box"}, "minecraft:material_instances": {"*": {"texture": "t_box"}}}"#;
    a.put(
        "behavior_packs/bp/blocks/box.json",
        &thing("block", "t:box", block),
    );
    a.put(
        "behavior_packs/bp/blocks/plain.json",
        &thing(
            "block",
            "t:plain",
            r#"{"minecraft:geometry": "minecraft:geometry.full_block"}"#,
        ),
    );
    a.put("resource_packs/rp/blocks.json", r#"{"format_version": [1, 1, 0], "t:plain": {"textures": {"up": "t_box", "down": "t_box"}}}"#);
    a.put(
        "resource_packs/rp/textures/terrain_texture.json",
        r#"{"texture_data": {"t_box": {"textures": "textures/box"}}}"#,
    );
    a.put(
        "resource_packs/rp/models/blocks/box.geo.json",
        r#"{"minecraft:geometry": [{"description": {"identifier": "geometry.box"}}]}"#,
    );
    assert_eq!(a.found("behavior_packs/bp"), []);
    assert_eq!(a.found("resource_packs/rp"), []);
    let c = check(
        &[pack_at(&a.0.join("behavior_packs/bp"))],
        &VanillaCatalog::empty(),
    );
    // a bear; three icons; a texture in a block and two in blocks.json; two models; two manifests
    assert_eq!((c.joined, c.away), (11, 0));
}

#[test]
fn each_thing_that_does_not_reach_the_other_pack_is_said() {
    let a = AddOn::new("loose");
    // its author says it is not to be spawned: told, and no defect
    let helper = thing("entity", "t:seat", "{}");
    let helper = helper.replace(r#""t:seat""#, r#""t:seat", "is_spawnable": false"#);
    a.put("behavior_packs/bp/entities/seat.json", &helper);
    a.put(
        "behavior_packs/bp/entities/ghost.json",
        &thing("entity", "t:ghost", "{}"),
    );
    a.put(
        "behavior_packs/bp/entities/cow.json",
        &thing("entity", "minecraft:cow", "{}"),
    );
    a.put(
        "resource_packs/rp/entity/old.json",
        &thing("client_entity", "t:old", "{}"),
    );
    a.put(
        "resource_packs/rp/entity/other.json",
        &thing("client_entity", "other:thing", "{}"),
    );
    a.put(
        "behavior_packs/bp/blocks/mute.json",
        &thing("block", "t:mute", r#"{"minecraft:friction": 0.4}"#),
    );
    let newer = fs::read_to_string(a.0.join("resource_packs/rp/manifest.json")).unwrap();
    a.put(
        "resource_packs/rp/manifest.json",
        &newer.replace("[1, 1, 0]", "[1, 10, 0]"),
    );
    let expected = [
        (Loose::EntityNotDrawn, "t:ghost", "minecraft:client_entity"),
        (Loose::HiddenEntity, "t:seat", "minecraft:client_entity"),
        (Loose::BlockNotDrawn, "t:mute", "blocks.json"),
        (Loose::EntityNotThere, "t:old", "minecraft:entity"),
        (Loose::OldPartner, "rp", "bp 1.2.0 < 1.10.0"),
    ]
    .map(|(k, o, w)| (k, o.to_string(), w.to_string()));
    assert_eq!(a.found("behavior_packs/bp"), expected);
    assert_eq!(a.found("resource_packs/rp"), expected);
}

/// Half an add-on is not judged by what its other half has.
#[test]
fn a_pack_whose_partner_is_away_is_asked_for_nothing() {
    let a = AddOn::new("alone");
    a.put(
        "behavior_packs/bp/entities/ghost.json",
        &thing("entity", "t:ghost", "{}"),
    );
    fs::remove_dir_all(a.0.join("resource_packs")).unwrap();
    let one = [pack_at(&a.0.join("behavior_packs/bp"))];
    let c = check(&one, &VanillaCatalog::empty());
    assert!(!c.is_whole() && c.loose.is_empty());
    assert_eq!(c.away, 1);
    assert_eq!(together(&one).0.len(), 1);
}
