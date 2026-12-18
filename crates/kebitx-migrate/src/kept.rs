//! What Bedrock worlds keep beside their blocks: which block entity each block carries and how
//! each kind of entity is saved. Learned from worlds the game saved, to write them the same way.
//!
//! Only kinds and counts are learned: which fields a thing always has, of which type, and the
//! number they have there. Never a place, a name somebody gave, nor the text of a sign: a text is
//! kept only if it is one of the game's identifiers, and the same in at least five things. Of an
//! entity, what has happened to it is not its kind's: a number stays only if all have the same.

use kebitx_core::nbt::Nbt;
use kebitx_world::bedrock::{for_each_part, scan};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// The same in fewer than this could be chance.
const SAME_SEEN: u64 = 5;
/// Of 100 blocks, how many have the block entity for it to be the block's: what is left of a
/// broken one stays for a while where another block is now.
const CARRIED_OF_100: u64 = 99;
/// Fields that are the thing's own: its place, its identity, what it holds.
const OWN: &[&str] = &["id", "x", "y", "z", "UniqueID", "identifier", "Pos"];

/// A field's NBT type, and the value most have: empty for a list or a compound, and `*` for a
/// text that is not always the same.
pub type Fields = BTreeMap<String, (u8, String)>;

/// The block entity a Bedrock block carries.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Holder {
    /// Bedrock's name for it: `Chest`.
    pub id: String,
    pub seen: u64,
    /// What every one of them has.
    pub fields: Fields,
}

/// How worlds save a kind of entity.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Being {
    pub seen: u64,
    /// How many stay when nobody is near.
    pub persistent: u64,
    /// The parts of its definition that are on -> in how many.
    pub groups: BTreeMap<String, u64>,
    pub fields: Fields,
}

impl Being {
    /// The parts most of them have on, the one with its own name first.
    pub fn definitions(&self, id: &str) -> Vec<String> {
        let own = format!("minecraft:{id}");
        let mut most: Vec<String> = self
            .groups
            .iter()
            .filter(|(_, n)| **n * 2 > self.seen)
            .map(|(g, _)| g.clone())
            .collect();
        most.sort_by_key(|g| *g != own);
        most
    }
}

/// What one world showed.
#[derive(Debug, Default, Clone)]
pub struct Kept {
    /// Bedrock's block -> what it carries.
    pub holders: BTreeMap<String, Holder>,
    /// Bedrock's entity (`cow`), its young (`cow|baby`) or a villager of a trade
    /// (`villager_v2|farmer`) -> how it is saved.
    pub beings: BTreeMap<String, Being>,
    /// Blocks whose item is saved without the block inside it: `hopper`.
    pub bare_items: BTreeSet<String>,
}

pub(crate) fn plain(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_:.-/".contains(c))
}

/// Type and value of a field, as the table writes them.
fn value_of(nbt: &Nbt) -> Option<(u8, String)> {
    Some(match nbt {
        Nbt::Byte(v) => (1, v.to_string()),
        Nbt::Short(v) => (2, v.to_string()),
        Nbt::Int(v) => (3, v.to_string()),
        // a long is an identity or a moment: none, or the start
        Nbt::Long(v) => (4, if *v < 0 { "-1" } else { "0" }.to_string()),
        Nbt::Float(v) => (5, v.to_string()),
        Nbt::String(s) => (8, s.clone()),
        Nbt::List(_) => (9, String::new()),
        Nbt::Compound(_) => (10, String::new()),
        _ => return None,
    })
}

/// A field as NBT. `None` for a compound, or a text that is not always the same: those have to
/// come from what is converted.
pub fn default_of(kind: u8, value: &str) -> Option<Nbt> {
    Some(match kind {
        1 => Nbt::Byte(value.parse().ok()?),
        2 => Nbt::Short(value.parse().ok()?),
        3 => Nbt::Int(value.parse().ok()?),
        4 => Nbt::Long(value.parse().ok()?),
        5 => Nbt::Float(value.parse().ok()?),
        8 if value != "*" => Nbt::String(value.to_string()),
        9 => Nbt::List(Vec::new()),
        _ => return None,
    })
}

/// Counts the fields of things of one kind.
#[derive(Default)]
struct Counted {
    seen: u64,
    fields: BTreeMap<(String, u8), (u64, HashMap<String, u64>)>,
}

impl Counted {
    fn add(&mut self, nbt: &Nbt) {
        self.seen += 1;
        let Nbt::Compound(fields) = nbt else {
            return;
        };
        for (key, value) in fields {
            if OWN.contains(&key.as_str()) {
                continue;
            }
            if let Some((kind, text)) = value_of(value) {
                let field = self.fields.entry((key.clone(), kind)).or_default();
                field.0 += 1;
                *field.1.entry(text).or_default() += 1;
            }
        }
    }

    /// What every block entity has. A number not most of them have is left at zero.
    fn of_block(self) -> Fields {
        self.always(|seen, kind, values| {
            let (value, n) = most(values)?;
            Some(match kind {
                8 if values.len() == 1 && n >= SAME_SEEN && is_identifier(&value) => value,
                8 => "*".to_string(),
                9 | 10 => value,
                _ if n * 2 > seen => value,
                _ => "0".to_string(),
            })
        })
    }

    /// What every entity has, if it is the same in all: a zero is not kept, as the game itself
    /// leaves it out.
    fn of_being(self) -> Fields {
        self.always(|seen, kind, values| {
            let (value, n) = most(values)?;
            let same = n == seen && (seen >= SAME_SEEN || kind == 4);
            (kind == 9 || (kind < 8 && same && value != "0")).then_some(value)
        })
    }

    fn always(self, value: impl Fn(u64, u8, &HashMap<String, u64>) -> Option<String>) -> Fields {
        let seen = self.seen;
        self.fields
            .iter()
            .filter(|((key, _), (n, _))| *n == seen && plain(key))
            .filter_map(|((key, kind), (_, values))| {
                Some((key.clone(), (*kind, value(seen, *kind, values)?)))
            })
            .collect()
    }
}

/// The value most have; of two as common, always the same one.
fn most(values: &HashMap<String, u64>) -> Option<(String, u64)> {
    values
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(v, n)| (v.clone(), *n))
}

fn is_identifier(text: &str) -> bool {
    text.strip_prefix("minecraft:").is_some_and(plain)
}

fn text(nbt: &Nbt, key: &str) -> String {
    match nbt.get(key) {
        Some(Nbt::String(s)) => s.clone(),
        _ => String::new(),
    }
}

/// The parts of its definition an entity has on: `+` puts one and `-` takes it away, in order.
fn groups_of(entity: &Nbt) -> Vec<String> {
    let mut on: Vec<String> = Vec::new();
    if let Some(Nbt::List(list)) = entity.get("definitions") {
        for item in list {
            let Nbt::String(item) = item else { continue };
            if let Some(off) = item.strip_prefix('-') {
                on.retain(|g| g != off);
            } else {
                let group = item.strip_prefix('+').unwrap_or(item).to_string();
                if plain(&group) && !on.contains(&group) {
                    on.push(group);
                }
            }
        }
    }
    on
}

/// The name an entity's kind has in the table: its young and each trade apart.
pub fn being_key(id: &str, baby: bool, profession: &str) -> String {
    if baby {
        format!("{id}|baby")
    } else if !profession.is_empty() && profession != "none" {
        format!("{id}|{profession}")
    } else {
        id.to_string()
    }
}

/// Reads a Bedrock world for what its blocks carry and how its entities are saved. `blocks` is
/// how many of each block it has, as `kebitx_world::inspect` says.
pub fn learn(world: &Path, blocks: &BTreeMap<String, u64>) -> Result<Kept, String> {
    type Held = (usize, Nbt);
    let mut held: HashMap<(i32, i32, i32, i32), Vec<Held>> = HashMap::new();
    let mut bare_items: BTreeSet<String> = BTreeSet::new();
    let mut beings: BTreeMap<String, (Counted, u64, BTreeMap<String, u64>)> = BTreeMap::new();
    scan(
        world,
        &mut |_, _| true,
        &mut |_, _, _, _, _| {},
        &mut |dim, be| {
            if let Some(Nbt::List(items)) = be.get("Items") {
                for item in items.iter().filter(|i| i.get("Block").is_none()) {
                    let name = text(item, "Name");
                    if let (Some(id), true) =
                        (name.strip_prefix("minecraft:"), blocks.contains_key(&name))
                    {
                        bare_items.insert(id.to_string());
                    }
                }
            }
            let at = |k: &str| be.get(k).and_then(Nbt::as_i64).unwrap_or(0);
            let (x, y, z) = (at("x"), at("y"), at("z"));
            let index = ((x & 15) << 8 | (z & 15) << 4 | (y & 15)) as usize;
            held.entry((dim, (x >> 4) as i32, (y >> 4) as i32, (z >> 4) as i32))
                .or_default()
                .push((index, be.clone()));
        },
        &mut |_, entity| {
            let id = text(entity, "identifier");
            let Some(id) = id.strip_prefix("minecraft:").filter(|i| plain(i)) else {
                return;
            };
            let on = |k: &str| entity.get(k).and_then(Nbt::as_i64).unwrap_or(0) != 0;
            let profession = text(entity, "PreferredProfession");
            if !profession.is_empty() && !plain(&profession) {
                return;
            }
            let being = beings
                .entry(being_key(id, on("IsBaby"), &profession))
                .or_default();
            being.0.add(entity);
            being.1 += u64::from(on("Persistent"));
            for group in groups_of(entity) {
                *being.2.entry(group).or_default() += 1;
            }
        },
    )?;
    let mut carried: BTreeMap<(String, String), Counted> = BTreeMap::new();
    for_each_part(world, &mut |_, _| true, &mut |dim, x, y, z, layer| {
        let Some(list) = held.get(&(dim, x, i32::from(y), z)) else {
            return;
        };
        let Some(indices) = layer.indices() else {
            return;
        };
        for (index, be) in list {
            let Some(block) = layer.name(usize::from(indices[*index])) else {
                continue;
            };
            carried
                .entry((block.to_string(), text(be, "id")))
                .or_default()
                .add(be);
        }
    })?;
    let mut out = Kept {
        bare_items,
        ..Default::default()
    };
    for ((block, id), counted) in carried {
        let of = blocks.get(&block).copied().unwrap_or(0);
        let name = block.strip_prefix("minecraft:").unwrap_or(&block);
        if counted.seen * 100 < of * CARRIED_OF_100 || !plain(name) || !plain(&id) {
            continue;
        }
        out.holders.insert(
            name.to_string(),
            Holder {
                id,
                seen: counted.seen,
                fields: counted.of_block(),
            },
        );
    }
    for (key, (counted, persistent, groups)) in beings {
        // of the young and of each trade, the parts of the definition; the rest is the kind's
        let key_is_kind = !key.contains('|');
        out.beings.insert(
            key,
            Being {
                seen: counted.seen,
                persistent,
                groups,
                fields: if key_is_kind {
                    counted.of_being()
                } else {
                    Fields::new()
                },
            },
        );
    }
    Ok(out)
}

/// Fields as one column of the table, and back.
pub(crate) fn write_fields(fields: &Fields) -> String {
    fields
        .iter()
        .map(|(k, (kind, v))| format!("{k}={kind}={v}"))
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn read_fields(text: &str) -> Option<Fields> {
    text.split(',')
        .filter(|f| !f.is_empty())
        .map(|f| {
            let mut parts = f.split('=');
            let (key, kind, value) = (parts.next()?, parts.next()?, parts.next()?);
            let kind: u8 = kind.parse().ok()?;
            let fits = match kind {
                8 => value == "*" || plain(value),
                9 | 10 => value.is_empty(),
                _ => default_of(kind, value).is_some(),
            };
            (plain(key) && fits && parts.next().is_none())
                .then(|| (key.to_string(), (kind, value.to_string())))
        })
        .collect()
}

pub(crate) fn write_groups(groups: &BTreeMap<String, u64>) -> String {
    groups
        .iter()
        .map(|(g, n)| format!("{g}={n}"))
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn read_groups(text: &str) -> Option<BTreeMap<String, u64>> {
    text.split(',')
        .filter(|g| !g.is_empty())
        .map(|g| {
            let (group, n) = g.split_once('=')?;
            plain(group).then_some((group.to_string(), n.parse().ok()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thing(fields: &[(&str, Nbt)]) -> Nbt {
        Nbt::Compound(
            fields
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }

    #[test]
    fn what_all_have_is_kept_and_what_somebody_wrote_is_not() {
        let mut counted = Counted::default();
        for i in 0..6i8 {
            let mut fields = vec![
                ("id", Nbt::String("Chest".into())),
                ("x", Nbt::Int(i32::from(i))),
                ("Findable", Nbt::Byte(i8::from(i == 3))),
                ("Items", Nbt::List(vec![])),
                ("type", Nbt::String("minecraft:sand".into())),
                ("Text", Nbt::String(format!("note {i}"))),
                ("Owner", Nbt::Long(-900 - i64::from(i))),
            ];
            if i > 0 {
                fields.push(("pairx", Nbt::Int(4)));
            }
            counted.add(&thing(&fields));
        }
        let fields = counted.of_block();
        let expected = "Findable=1=0,Items=9=,Owner=4=-1,Text=8=*,type=8=minecraft:sand";
        assert_eq!(write_fields(&fields), expected);
        assert_eq!(read_fields(expected), Some(fields));
        // the same text in few could be somebody's
        let mut few = Counted::default();
        few.add(&thing(&[("Text", Nbt::String("hello".into()))]));
        assert_eq!(few.of_block()["Text"].1, "*");
        // an identity many share is not one of the game's identifiers
        let mut village = Counted::default();
        let mut beings = Counted::default();
        for i in 0..6i32 {
            let one = thing(&[
                ("Dwelling", Nbt::String("16443b6c-3ddf".into())),
                ("Air", Nbt::Short(300)),
                ("Tier", Nbt::Int(i / 5)),
                ("Dead", Nbt::Byte(0)),
                ("Target", Nbt::Long(-1)),
            ]);
            village.add(&one);
            beings.add(&one);
        }
        assert_eq!(village.of_block()["Dwelling"].1, "*");
        assert_eq!(write_fields(&beings.of_being()), "Air=2=300,Target=4=-1");
        for wrong in ["a=1", "a=1=x", "a=9=1", "a=3=1=2", "a b=3=1"] {
            assert_eq!(read_fields(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn an_entity_keeps_the_parts_most_have_on() {
        let cow = |list: &[&str]| {
            thing(&[(
                "definitions",
                Nbt::List(list.iter().map(|d| Nbt::String(d.to_string())).collect()),
            )])
        };
        // young, then not: what was taken away is not on
        let grown = cow(&[
            "+minecraft:cow",
            "+minecraft:cow_baby",
            "-minecraft:cow_baby",
            "+minecraft:cow_adult",
        ]);
        assert_eq!(groups_of(&grown), ["minecraft:cow", "minecraft:cow_adult"]);
        let being = Being {
            seen: 4,
            persistent: 4,
            groups: read_groups("a_first=4,minecraft:cow=4,minecraft:cow_adult=3,minecraft:odd=2")
                .unwrap(),
            fields: Fields::new(),
        };
        assert_eq!(
            being.definitions("cow"),
            ["minecraft:cow", "a_first", "minecraft:cow_adult"]
        );
        assert_eq!(being_key("cow", true, ""), "cow|baby");
        assert_eq!(
            being_key("villager_v2", false, "farmer"),
            "villager_v2|farmer"
        );
        assert_eq!(being_key("villager_v2", false, "none"), "villager_v2");
    }
}
