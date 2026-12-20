//! What Bedrock's numbers mean, where a world shows it.
//!
//! A vine needs a wall behind it, a rail joins the rails beside it, water that flows is one less
//! deep than what it comes from. So the blocks around one say what its number means: over some
//! hundreds of thousands of them, `vine_direction_bits=1` has a wall to the south 98.9 times of a
//! hundred, and to the other sides 12 to 24. That was counted in nine places of a world, and the
//! table that comes with kebitx (`learned_states.txt`) says each meaning with how it was found:
//!
//! - `world`: counted so; the last two numbers are how many agreed, and of how many;
//! - `order`: two lists of as many numbers, one by one;
//! - `words`: the names say it (`double_top`, `upper`);
//! - `rest`: the only value of one left with the only one of the other.
//!
//! Three kinds of lines:
//!
//! - `rule`, blocks, a state, Java's property, and what each value is;
//! - `bits`, the same for a number where each bit is a property of its own;
//! - `twin`, a block that in Java is another, by what a state of it says;
//! - `own`, a state that is Bedrock's own account of something, with no place in Java: whether a
//!   leaf is to be looked at again, or the snow was once over grass. Nothing of the block is lost
//!   with it.
//!
//! They are for what the game itself converted nowhere, and count as resting on less than that.
//! Two more are worked out here, from the values each side has: an order ([`by_order`]) and words
//! ([`by_words`]).

use crate::states::BlockState;
use std::collections::{BTreeMap, BTreeSet};

/// What the values of a state are in Java.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Java's blocks, by name; `*` stands for any beginning.
    pub blocks: Vec<String>,
    pub state: String,
    /// Java's property. For bits it is empty: each is its own.
    pub prop: String,
    /// Bedrock's value -> Java's; or each bit -> the property that is `true` with it.
    pub values: BTreeMap<String, String>,
    pub how: String,
    pub agreed: u64,
    pub seen: u64,
}

/// A block that in Java is another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Twin {
    /// Bedrock's, with the states that say it is that one.
    pub bedrock: BlockState,
    pub java: BlockState,
    pub how: String,
    pub agreed: u64,
    pub seen: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meant {
    pub rules: Vec<Rule>,
    pub twins: Vec<Twin>,
    /// Bedrock's states that say nothing of the block.
    pub own: BTreeSet<String>,
    /// The number of a colour -> its name.
    pub colors: BTreeMap<u32, String>,
}

/// Java's block, its properties and the values of each.
type Props = BTreeMap<String, BTreeSet<String>>;

fn how(text: &str) -> Option<String> {
    matches!(text, "world" | "order" | "words" | "rest" | "game").then(|| text.to_string())
}

impl Meant {
    /// A line of the table, if it is one of these and is right.
    pub fn read(&mut self, fields: &[&str]) -> Option<()> {
        let numbers = |agreed: &str, seen: &str| -> Option<(u64, u64)> {
            let both = (agreed.parse().ok()?, seen.parse().ok()?);
            (both.0 <= both.1).then_some(both)
        };
        let plain = |w: &str| !w.is_empty() && w.chars().all(is_plain);
        match fields {
            [kind @ ("rule" | "bits"), blocks, state, prop, values, by, agreed, seen] => {
                let (agreed, seen) = numbers(agreed, seen)?;
                let values: BTreeMap<String, String> = values
                    .split(',')
                    .map(|v| v.split_once('=').filter(|(a, b)| plain(a) && plain(b)))
                    .map(|v| v.map(|(a, b)| (a.to_string(), b.to_string())))
                    .collect::<Option<_>>()?;
                let blocks: Vec<String> = blocks.split(',').map(str::to_string).collect();
                let bits = *kind == "bits";
                let named = |b: &String| plain(b.strip_prefix('*').unwrap_or(b)) || b == "*";
                if !plain(state) || bits != (*prop == "-") || !blocks.iter().all(named) {
                    return None;
                }
                self.rules.push(Rule {
                    blocks,
                    state: state.to_string(),
                    prop: if bits {
                        String::new()
                    } else {
                        prop.to_string()
                    },
                    values,
                    how: how(by)?,
                    agreed,
                    seen,
                });
            }
            ["twin", bedrock, java, by, agreed, seen] => {
                let (agreed, seen) = numbers(agreed, seen)?;
                let state = |text: &str| {
                    let s = BlockState::from_java_text(text);
                    let each = s.props.iter().all(|(k, v)| plain(k) && plain(v));
                    (plain(&s.block) && each).then_some(s)
                };
                self.twins.push(Twin {
                    bedrock: state(bedrock)?,
                    java: state(java)?,
                    how: how(by)?,
                    agreed,
                    seen,
                });
            }
            ["own", state] if plain(state) => {
                self.own.insert(state.to_string());
            }
            ["color", number, name, by] if plain(name) => {
                how(by)?;
                let new = self.colors.insert(number.parse().ok()?, name.to_string());
                new.is_none().then_some(())?;
            }
            _ => return None,
        }
        Some(())
    }

    pub fn write(&self, out: &mut String) {
        for r in &self.rules {
            let kind = if r.prop.is_empty() { "bits" } else { "rule" };
            let prop = if r.prop.is_empty() { "-" } else { &r.prop };
            let values: Vec<String> = r.values.iter().map(|(a, b)| format!("{a}={b}")).collect();
            out.push_str(&format!(
                "{kind}\t{}\t{}\t{prop}\t{}\t{}\t{}\t{}\n",
                r.blocks.join(","),
                r.state,
                values.join(","),
                r.how,
                r.agreed,
                r.seen
            ));
        }
        for t in &self.twins {
            out.push_str(&format!(
                "twin\t{}\t{}\t{}\t{}\t{}\n",
                t.bedrock.text(),
                t.java.text(),
                t.how,
                t.agreed,
                t.seen
            ));
        }
        for state in &self.own {
            out.push_str(&format!("own\t{state}\n"));
        }
        // the four no sheep has take their place among Java's, whose order the others have
        let by = |name: &str| match name {
            "magenta" | "lime" | "purple" | "green" => "order",
            _ => "game",
        };
        for (number, name) in &self.colors {
            out.push_str(&format!("color\t{number}\t{name}\t{}\n", by(name)));
        }
    }

    /// The twin of a Bedrock block, with the most it asks for.
    pub fn twin(&self, bedrock: &BlockState) -> Option<&Twin> {
        self.twins
            .iter()
            .filter(|t| {
                t.bedrock.block == bedrock.block
                    && (t.bedrock.props.iter()).all(|(k, v)| bedrock.props.get(k) == Some(v))
            })
            .max_by_key(|t| t.bedrock.props.len())
    }

    /// Java's properties for a state of a block, if a line says them and the block has them.
    pub fn java_of(
        &self,
        block: &str,
        props: &Props,
        state: &str,
        value: &str,
    ) -> Option<Vec<(String, String)>> {
        let mut out: Vec<(String, String)> = Vec::new();
        self.rules
            .iter()
            .filter(|r| r.state == state && r.blocks.iter().any(|b| is_named(b, block)))
            .filter_map(|r| {
                if !r.prop.is_empty() {
                    let java = r.values.get(value)?;
                    let there = props.get(&r.prop)?.contains(java);
                    return there.then(|| vec![(r.prop.clone(), java.clone())]);
                }
                let number: u32 = value.parse().ok()?;
                let each = r.values.iter().map(|(bit, prop)| {
                    let bit: u32 = bit.parse().ok()?;
                    props.contains_key(prop).then_some(())?;
                    Some((prop.clone(), (number & bit != 0).to_string()))
                });
                each.collect::<Option<Vec<_>>>()
            })
            .for_each(|one| out.extend(one));
        (!out.is_empty()).then_some(out)
    }

    /// The way back: Bedrock's state and value for one of Java's properties. A property that is a
    /// bit of a number gives the bit, to be added to the others: see [`Meant::bit_of`].
    pub fn bedrock_of(&self, block: &str, prop: &str, value: &str) -> Option<(String, String)> {
        self.rules
            .iter()
            .filter(|r| r.prop == prop && r.blocks.iter().any(|b| is_named(b, block)))
            .find_map(|r| {
                let mut all = r.values.iter().filter(|(_, java)| *java == value);
                let (Some((bedrock, _)), None) = (all.next(), all.next()) else {
                    return None;
                };
                Some((r.state.clone(), bedrock.clone()))
            })
    }

    /// The state where a property is a bit, and which.
    pub fn bit_of(&self, block: &str, prop: &str) -> Option<(&str, u32)> {
        self.rules
            .iter()
            .filter(|r| r.prop.is_empty() && r.blocks.iter().any(|b| is_named(b, block)))
            .find_map(|r| {
                let (bit, _) = r.values.iter().find(|(_, p)| *p == prop)?;
                Some((r.state.as_str(), bit.parse().ok()?))
            })
    }

    /// The colour in a bed's name, as a number.
    pub fn bed_color(&self, java_block: &str) -> Option<u32> {
        let name = java_block.strip_suffix("_bed")?;
        let found = self.colors.iter().find(|(_, n)| *n == name);
        found.map(|(number, _)| *number)
    }

    /// The way back for a block that is the twin of another: Bedrock's, with the states it takes.
    pub fn back(&self, java: &BlockState) -> Option<&Twin> {
        self.twins
            .iter()
            .filter(|t| {
                t.java.block == java.block
                    && t.java
                        .props
                        .iter()
                        .all(|(k, v)| java.props.get(k) == Some(v))
            })
            .max_by_key(|t| (t.java.props.len(), t.agreed))
    }
}

fn is_plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_:.-".contains(c)
}

fn is_named(pattern: &str, block: &str) -> bool {
    match pattern.strip_prefix('*') {
        Some(end) => block.ends_with(end),
        None => pattern == block,
    }
}

/// Numbers one after another, from the lowest.
fn in_a_row(values: &BTreeSet<String>) -> Option<(u32, u32)> {
    let numbers: BTreeSet<u32> = values
        .iter()
        .map(|v| v.parse().ok())
        .collect::<Option<_>>()?;
    let (low, high) = (*numbers.first()?, *numbers.last()?);
    (numbers.len() == values.len() && (high - low + 1) as usize == values.len())
        .then_some((low, high))
}

/// A number among as many as the only property of the block with as many: the first is the first.
/// Three or more: two could be anything.
pub fn by_order(values: &BTreeSet<String>, props: &Props, value: &str) -> Option<(String, String)> {
    let (low, _) = in_a_row(values).filter(|_| values.len() > 2)?;
    let mut alike = props
        .iter()
        .filter(|(_, v)| v.len() == values.len())
        .filter_map(|(p, v)| Some((p, in_a_row(v)?.0)));
    let (Some((prop, first)), None) = (alike.next(), alike.next()) else {
        return None;
    };
    let java = (value.parse::<u32>().ok()?.checked_sub(low)? + first).to_string();
    props[prop].contains(&java).then(|| (prop.clone(), java))
}

fn words(text: &str) -> BTreeSet<&str> {
    let bare = text.rsplit(':').next().unwrap_or(text);
    bare.split('_').filter(|w| !w.is_empty()).collect()
}

/// Which of one property's values each word is: the same one, then one that has it among its
/// words or is among them, and at last the only one left with the only one left. `None` if any has
/// none, or two.
fn paired<'a>(
    values: &'a BTreeSet<String>,
    java: &'a BTreeSet<String>,
) -> Option<BTreeMap<&'a str, &'a str>> {
    if values.len() > java.len() || values.iter().any(|v| v.parse::<u32>().is_ok()) {
        return None;
    }
    let mut out: BTreeMap<&str, &str> = BTreeMap::new();
    for v in values.iter().filter(|v| java.contains(*v)) {
        out.insert(v, v);
    }
    let free = |out: &BTreeMap<&str, &str>| -> (Vec<&'a str>, Vec<&'a str>) {
        let there = |all: &'a BTreeSet<String>, used: Vec<&str>| {
            let all = all.iter().map(String::as_str);
            all.filter(|v| !used.contains(v)).collect()
        };
        (
            there(values, out.keys().copied().collect()),
            there(java, out.values().copied().collect()),
        )
    };
    let (mine, theirs) = free(&out);
    for v in mine {
        let a = words(v);
        let mut near = theirs.iter().filter(|j| {
            let b = words(j);
            a.is_subset(&b) || b.is_subset(&a)
        });
        if let (Some(one), None) = (near.next(), near.next()) {
            out.insert(v, one);
        }
    }
    if let ([v], [j]) = (free(&out).0.as_slice(), free(&out).1.as_slice()) {
        out.insert(v, j);
    }
    let different: BTreeSet<&str> = out.values().copied().collect();
    (out.len() == values.len() && different.len() == out.len() && values.len() > 1).then_some(out)
}

/// A word among the words of a property of the block: the one whose name shares a word with the
/// state's, or the only one they fit.
pub fn by_words(
    state: &str,
    values: &BTreeSet<String>,
    props: &Props,
    value: &str,
) -> Option<(String, String)> {
    let fits: Vec<(&String, BTreeMap<&str, &str>)> = props
        .iter()
        .filter_map(|(p, java)| Some((p, paired(values, java)?)))
        .collect();
    let named: Vec<&(&String, BTreeMap<&str, &str>)> = fits
        .iter()
        .filter(|(p, _)| !words(p).is_disjoint(&words(state)))
        .collect();
    let (prop, pairs) = match (named.as_slice(), fits.as_slice()) {
        ([one], _) => one,
        ([], [one]) => one,
        _ => return None,
    };
    Some((prop.to_string(), pairs.get(value)?.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learned::Learned;

    fn set(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|v| v.to_string()).collect()
    }
    fn props(all: &[(&str, &[&str])]) -> Props {
        let each = all.iter().map(|(p, v)| (p.to_string(), set(v)));
        each.collect()
    }
    fn is(got: Option<(String, String)>, prop: &str, value: &str) {
        assert_eq!(got, Some((prop.to_string(), value.to_string())));
    }

    #[test]
    fn as_many_numbers_go_one_by_one_and_others_are_not_guessed() {
        let leaves = props(&[
            ("segment_amount", &["1", "2", "3", "4"]),
            ("facing", &["north", "south", "east", "west"]),
        ]);
        let growth = set(&["0", "1", "2", "3"]);
        is(by_order(&growth, &leaves, "0"), "segment_amount", "1");
        is(by_order(&growth, &leaves, "3"), "segment_amount", "4");
        assert_eq!(by_order(&growth, &leaves, "4"), None);
        // eight against four: which are the same is not known
        let eight = set(&["0", "1", "2", "3", "4", "5", "6", "7"]);
        assert_eq!(by_order(&eight, &leaves, "2"), None);
        // a switch, or two lists alike
        let two = props(&[("stage", &["0", "1"])]);
        assert_eq!(by_order(&set(&["0", "1"]), &two, "1"), None);
        let twice = props(&[("a", &["0", "1", "2"]), ("b", &["0", "1", "2"])]);
        assert_eq!(by_order(&set(&["0", "1", "2"]), &twice, "1"), None);
    }

    #[test]
    fn words_go_by_what_they_share_and_the_one_left_with_the_one_left() {
        let stairs = props(&[
            ("half", &["top", "bottom"]),
            (
                "shape",
                &[
                    "straight",
                    "inner_left",
                    "inner_right",
                    "outer_left",
                    "outer_right",
                ],
            ),
        ]);
        let corner = set(&[
            "none",
            "inner_left",
            "inner_right",
            "outer_left",
            "outer_right",
        ]);
        is(
            by_words("minecraft:corner", &corner, &stairs, "none"),
            "shape",
            "straight",
        );
        is(
            by_words("minecraft:corner", &corner, &stairs, "outer_left"),
            "shape",
            "outer_left",
        );
        let wall = props(&[
            ("north", &["none", "low", "tall"]),
            ("east", &["none", "low", "tall"]),
        ]);
        let side = set(&["none", "short", "tall"]);
        is(
            by_words("wall_connection_type_east", &side, &wall, "short"),
            "east",
            "low",
        );
        assert_eq!(by_words("wall_type", &side, &wall, "short"), None, "either");
        let bamboo = props(&[("leaves", &["none", "small", "large"])]);
        let leaf = set(&["no_leaves", "small_leaves", "large_leaves"]);
        is(
            by_words("bamboo_leaf_size", &leaf, &bamboo, "no_leaves"),
            "leaves",
            "none",
        );
        let tip = props(&[(
            "thickness",
            &["tip_merge", "tip", "frustum", "middle", "base"],
        )]);
        let thick = set(&["merge", "tip", "frustum", "middle", "base"]);
        is(
            by_words("dripstone_thickness", &thick, &tip, "merge"),
            "thickness",
            "tip_merge",
        );
        is(
            by_words("dripstone_thickness", &thick, &tip, "tip"),
            "thickness",
            "tip",
        );
        // nothing in common
        assert_eq!(by_words("mood", &set(&["glad", "sad"]), &wall, "sad"), None);
    }

    #[test]
    fn what_the_table_says_is_read_written_and_used_both_ways() {
        let meant = &Learned::embedded().meant;
        assert!(meant.rules.len() > 10 && meant.twins.len() > 10);
        assert_eq!(meant.colors.len(), 16);
        let vine = props(&[
            ("north", &["true", "false"]),
            ("east", &["true", "false"]),
            ("south", &["true", "false"]),
            ("west", &["true", "false"]),
            ("up", &["true", "false"]),
        ]);
        let got = meant
            .java_of("vine", &vine, "vine_direction_bits", "5")
            .unwrap();
        let on: Vec<&str> = got
            .iter()
            .filter(|(_, v)| v == "true")
            .map(|(p, _)| p.as_str())
            .collect();
        assert_eq!(on, ["south", "north"]);
        assert_eq!(
            meant.bit_of("vine", "west"),
            Some(("vine_direction_bits", 2))
        );
        // a door faces a quarter of a turn from what Bedrock says
        let door = props(&[("facing", &["north", "east", "south", "west"])]);
        let got = meant.java_of("oak_door", &door, "minecraft:cardinal_direction", "east");
        assert_eq!(got, Some(vec![("facing".to_string(), "north".to_string())]));
        assert_eq!(
            meant.bedrock_of("oak_door", "facing", "north"),
            Some((
                "minecraft:cardinal_direction".to_string(),
                "east".to_string()
            ))
        );
        // a block with no such property is left alone
        assert_eq!(
            meant.java_of("oak_door", &vine, "minecraft:cardinal_direction", "east"),
            None
        );
        let grass = |t: &str| BlockState::from_java_text(&format!("seagrass[sea_grass_type={t}]"));
        let twin = meant.twin(&grass("double_top")).unwrap();
        assert_eq!(twin.java.text(), "tall_seagrass[half=upper]");
        assert_eq!(meant.back(&twin.java).unwrap(), twin);
        assert_eq!(
            meant.twin(&grass("default")).unwrap().java.text(),
            "seagrass"
        );
        assert!(meant.twin(&grass("other")).is_none());
    }

    #[test]
    fn a_line_that_is_not_right_is_refused() {
        for bad in [
            "rule\ta\tb\tc\t1=2\tworld\t3\t2",
            "rule\ta\tb\tc\t1\tworld\t1\t2",
            "rule\ta\tb\t-\t1=2\tworld\t1\t2",
            "bits\ta\tb\tc\t1=2\tworld\t1\t2",
            "rule\ta b\tb\tc\t1=2\tworld\t1\t2",
            "rule\ta\tb\tc\t1=2\tguess\t1\t2",
            "twin\ta[b=c d]\te\twords\t0\t0",
            "color\tx\twhite\tgame",
        ] {
            let fields: Vec<&str> = bad.split('\t').collect();
            assert_eq!(Meant::default().read(&fields), None, "{bad}");
        }
    }
}
