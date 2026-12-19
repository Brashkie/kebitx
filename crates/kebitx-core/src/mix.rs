//! All an entity plays at once, as in the game: the list of its `scripts.animate`, or its
//! controllers, each with how much of it is seen.
//!
//! A controller is in one of its states, and goes to another when an expression says so. What only
//! the game knows is no, until someone says otherwise: [`Mix::asks`] has what can be said.

use crate::animation::{known, run_scripts, Animation, Pose, Scripts, ATTACK};
use crate::json::Json;
use crate::molang::{Bones, Program, Scope};
use std::collections::{BTreeSet, HashMap};

/// The longest step in time: what scripts add up each frame comes out alike at any speed.
const STEP: f64 = 0.05;
/// Controllers inside controllers, and states gone through in a moment, at most.
const DEEPEST: usize = 8;
/// What one who looks at it is asked of, at most.
const MOST_ASKS: usize = 32;
/// The question of the legs: not one of the game's, but what several of them come from.
pub const WALKING: &str = "query.is_moving";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Play {
    Animation(usize),
    Controller(usize),
}

/// What plays, and how much of it.
type Plays = Vec<(Play, Option<Program>)>;

#[derive(Debug, Clone, Default)]
struct State {
    plays: Plays,
    goes: Vec<(usize, Program)>,
    /// How many seconds it takes to go to another.
    blend: f64,
}

#[derive(Debug, Clone)]
struct Controller {
    states: Vec<State>,
    begins: usize,
}

/// Where a controller is.
#[derive(Debug, Clone, Copy)]
struct Now {
    state: usize,
    since: f64,
    /// The state it comes from, and since when it was in it.
    from: Option<(usize, f64)>,
}

/// What an entity plays.
#[derive(Debug, Default)]
pub struct Mix {
    plays: Plays,
    controllers: Vec<Controller>,
    asks: Vec<(String, f64)>,
    running: Option<Running>,
}

#[derive(Debug)]
pub struct Running {
    time: f64,
    distance: f64,
    variables: HashMap<String, f64>,
    now: Vec<Now>,
}

/// An animation or a controller by the name its entity gives it, and where it is written.
pub struct Named<'a> {
    pub name: &'a str,
    pub id: &'a str,
    /// Its number among the animations, when it is one.
    pub animation: Option<usize>,
    /// Its body, when it is a controller.
    pub controller: Option<&'a Json>,
}

impl Mix {
    /// From what an entity's file says. `None` when it plays nothing by itself.
    pub fn read(entity: &Json, all: &[Named]) -> Option<Mix> {
        let says = ["minecraft:client_entity", "minecraft:attachable"]
            .iter()
            .find_map(|k| entity.get(k)?.get("description"))?;
        let mut mix = Mix::default();
        // each controller once, whatever names it
        let written: Vec<&Named> = all.iter().filter(|n| n.controller.is_some()).collect();
        let find = |name: &str| {
            let same = |n: &&Named| n.animation.is_some() && n.name.eq_ignore_ascii_case(name);
            // a controller may have the name of what it plays
            if let Some(n) = all.iter().find(same) {
                return n.animation.map(Play::Animation);
            }
            let mut names = written.iter();
            let i = names.position(|n| n.name.eq_ignore_ascii_case(name));
            i.map(Play::Controller)
        };
        mix.controllers = written
            .iter()
            .filter_map(|n| n.controller)
            .map(|body| controller(body, &find))
            .collect();
        let scripts = says.get("scripts").and_then(|s| s.get("animate"));
        mix.plays = match scripts {
            Some(list) => plays(list, &find),
            // before 1.10 all its controllers played
            None => {
                let mut out = Plays::new();
                let list = says.get("animation_controllers").and_then(Json::as_array);
                for c in list.into_iter().flatten() {
                    let id = c.as_str().or_else(|| {
                        let one = c.as_object()?;
                        one.values().next()?.as_str()
                    });
                    let same = |n: &&&Named| id.is_some_and(|i| n.id.eq_ignore_ascii_case(i));
                    if let Some(i) = written.iter().position(|n| same(&n)) {
                        out.push((Play::Controller(i), None));
                    }
                }
                out
            }
        };
        (!mix.plays.is_empty()).then_some(mix)
    }

    /// What can be said of it: what it does with it depends on them.
    pub fn learn(&mut self, animations: &[&Animation], scripts: &Scripts) {
        let mut asks = BTreeSet::new();
        for a in animations {
            a.programs().for_each(|p| p.asks(&mut asks));
        }
        let of_plays = |plays: &Plays, asks: &mut BTreeSet<String>| {
            let weights = plays.iter().filter_map(|(_, w)| w.as_ref());
            weights.for_each(|p| p.asks(asks));
        };
        of_plays(&self.plays, &mut asks);
        for state in self.controllers.iter().flat_map(|c| &c.states) {
            of_plays(&state.plays, &mut asks);
            state.goes.iter().for_each(|(_, p)| p.asks(&mut asks));
        }
        let mut sets = BTreeSet::new();
        for p in scripts.all() {
            p.asks(&mut asks);
            p.sets(&mut sets);
        }
        let walks = asks
            .iter()
            .any(|a| a.contains("move_speed") || a.contains("distance_moved") || a == WALKING);
        let yes_or_no = |a: &&String| {
            let name = a.split_once('.').map_or("", |(_, n)| n);
            let kind = ["is_", "has_", "can_"].iter().any(|k| name.starts_with(k));
            (kind || name.ends_with("_amount"))
                && !sets.contains(*a)
                && !["is_moving", "is_alive"].contains(&name)
        };
        let says = known(0.0, 0.0, true);
        let first = walks.then(|| (WALKING.to_string(), 1.0));
        let rest = asks.iter().filter(yes_or_no).map(|a| {
            let name = a.strip_prefix("query.").unwrap_or(a);
            (a.clone(), says.queries.get(name).copied().unwrap_or(0.0))
        });
        self.asks = first.into_iter().chain(rest).take(MOST_ASKS).collect();
    }

    /// Stops where it is, to be gone through apart; and goes on from there.
    pub fn leave(&mut self) -> Option<Running> {
        self.running.take()
    }
    pub fn resume(&mut self, from: Option<Running>) {
        self.running = from;
    }

    /// Each thing that can be said of it, `query.is_sneaking`, and what is said now.
    pub fn asks(&self) -> &[(String, f64)] {
        &self.asks
    }

    /// Says one of them. It goes on from where it was.
    pub fn say(&mut self, name: &str, value: f64) {
        if let Some(one) = self.asks.iter_mut().find(|(n, _)| n == name) {
            one.1 = value;
        }
    }

    fn scope(&self, time: f64, distance: f64) -> Scope {
        let walking = self.asks.iter().any(|(n, v)| n == WALKING && *v != 0.0);
        let mut scope = known(time, distance, walking);
        // under 0 is no attack, as the game's own controllers read it
        scope.variables.insert(ATTACK.to_string(), -1.0);
        for (name, v) in self.asks.iter().filter(|(n, _)| n != WALKING) {
            match name.strip_prefix("query.") {
                Some(query) => scope.queries.insert(query.to_string(), *v),
                None => scope.variables.insert(name.clone(), *v),
            };
        }
        scope
    }

    /// Where it puts each bone, `time` seconds after it began. What went before counts: going back
    /// in time is beginning again.
    pub fn pose(
        &mut self,
        time: f64,
        animations: &[&Animation],
        scripts: &Scripts,
        bones: &Bones,
    ) -> Pose {
        let mut run = match self.running.take() {
            Some(r) if r.time <= time && time - r.time < 5.0 => r,
            _ => {
                let mut scope = self.scope(0.0, 0.0);
                scope.bones.clone_from(bones);
                run_scripts(scripts, true, &mut scope);
                let begins = |c: &Controller| Now {
                    state: c.begins,
                    since: 0.0,
                    from: None,
                };
                Running {
                    time: 0.0,
                    distance: 0.0,
                    variables: scope.variables,
                    now: self.controllers.iter().map(begins).collect(),
                }
            }
        };
        let mut scope;
        loop {
            let step = (time - run.time).clamp(0.0, STEP);
            run.time += step;
            let walking = self
                .scope(0.0, 0.0)
                .queries
                .get("modified_move_speed")
                .copied();
            run.distance += step * 20.0 * walking.unwrap_or(0.0);
            scope = self.scope(run.time, run.distance);
            scope.bones.clone_from(bones);
            scope.queries.insert("delta_time".into(), step);
            // what is said of it wins over what its scripts kept
            for (name, v) in &run.variables {
                let said = self.asks.iter().any(|(n, _)| n == name);
                if !said && name != ATTACK {
                    scope.variables.insert(name.clone(), *v);
                }
            }
            run_scripts(scripts, false, &mut scope);
            run.variables.clone_from(&scope.variables);
            for (i, c) in self.controllers.iter().enumerate() {
                self.go(c, &mut run.now[i], run.time, animations, &mut scope);
            }
            if run.time + 1e-9 >= time {
                break;
            }
        }
        let mut pose = Pose::new();
        self.play(
            &self.plays,
            1.0,
            0.0,
            &run,
            animations,
            &mut scope,
            &mut pose,
            0,
        );
        self.running = Some(run);
        pose
    }

    /// Goes from state to state, while one of them says to.
    fn go(
        &self,
        c: &Controller,
        now: &mut Now,
        time: f64,
        animations: &[&Animation],
        scope: &mut Scope,
    ) {
        for _ in 0..DEEPEST {
            let Some(state) = c.states.get(now.state) else {
                return;
            };
            let gone = time - now.since;
            let ends = |p: &Play| match p {
                Play::Animation(i) => animations.get(*i).is_none_or(|a| a.over(gone)),
                Play::Controller(_) => true,
            };
            let (all, any) = (
                state.plays.iter().all(|(p, _)| ends(p)),
                state.plays.iter().any(|(p, _)| ends(p)),
            );
            let yes = |b: bool| f64::from(b);
            scope
                .queries
                .insert("all_animations_finished".into(), yes(all));
            scope
                .queries
                .insert("any_animation_finished".into(), yes(any));
            let next = state.goes.iter().find(|(_, when)| when.value(scope) != 0.0);
            let Some((next, _)) = next else { return };
            let from = (state.blend > 0.0).then_some((now.state, now.since));
            *now = Now {
                state: *next,
                since: time,
                from,
            };
        }
    }

    #[allow(clippy::too_many_arguments)] // all of one moment, and only called from here
    fn play(
        &self,
        plays: &Plays,
        weight: f64,
        since: f64,
        run: &Running,
        animations: &[&Animation],
        scope: &mut Scope,
        to: &mut Pose,
        deep: usize,
    ) {
        if deep > DEEPEST {
            return;
        }
        for (play, much) in plays {
            let weight = weight * much.as_ref().map_or(1.0, |w| w.value(scope));
            if weight == 0.0 {
                continue;
            }
            match *play {
                Play::Animation(i) => {
                    if let Some(a) = animations.get(i) {
                        a.add(run.time - since, weight, scope, to);
                    }
                }
                Play::Controller(i) => {
                    let (Some(c), Some(now)) = (self.controllers.get(i), run.now.get(i)) else {
                        continue;
                    };
                    let mut here = weight;
                    if let Some((state, since)) = now.from {
                        let state = &c.states[state];
                        let gone = ((run.time - now.since) / state.blend).clamp(0.0, 1.0);
                        here *= gone;
                        let before = weight * (1.0 - gone);
                        if before > 0.0 {
                            self.play(
                                &state.plays,
                                before,
                                since,
                                run,
                                animations,
                                scope,
                                to,
                                deep + 1,
                            );
                        }
                    }
                    if let Some(state) = c.states.get(now.state).filter(|_| here > 0.0) {
                        self.play(
                            &state.plays,
                            here,
                            now.since,
                            run,
                            animations,
                            scope,
                            to,
                            deep + 1,
                        );
                    }
                }
            }
        }
    }
}

/// `["walk", {"look": "query.x"}]`.
fn plays(list: &Json, find: &dyn Fn(&str) -> Option<Play>) -> Plays {
    let mut out = Plays::new();
    for one in list.as_array().into_iter().flatten() {
        if let Some(name) = one.as_str() {
            out.extend(find(name).map(|p| (p, None)));
        }
        for (name, when) in one.as_object().into_iter().flatten() {
            let when = match when {
                Json::Num(n) => Program::number(*n),
                // what cannot be read never plays
                Json::Str(s) => Program::read(s).unwrap_or(Program::number(0.0)),
                _ => continue,
            };
            out.extend(find(name).map(|p| (p, Some(when))));
        }
    }
    out
}

fn controller(body: &Json, find: &dyn Fn(&str) -> Option<Play>) -> Controller {
    let written = body.get("states").and_then(Json::as_object);
    let names: Vec<&String> = written.into_iter().flat_map(|s| s.keys()).collect();
    let place = |name: &str| names.iter().position(|n| n.eq_ignore_ascii_case(name));
    let states = written.into_iter().flatten().map(|(_, s)| {
        let goes = s.get("transitions").and_then(Json::as_array);
        let goes = goes.into_iter().flatten().filter_map(Json::as_object);
        State {
            plays: s
                .get("animations")
                .map(|a| plays(a, find))
                .unwrap_or_default(),
            goes: goes
                .flatten()
                .filter_map(|(to, when)| Some((place(to)?, Program::read(when.as_str()?)?)))
                .collect(),
            blend: match s.get("blend_transition") {
                Some(Json::Num(n)) if *n > 0.0 && n.is_finite() => *n,
                _ => 0.0,
            },
        }
    });
    let begins = body.get("initial_state").and_then(Json::as_str);
    Controller {
        states: states.collect(),
        // the one called so, when it does not say
        begins: place(begins.unwrap_or("default")).unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{animation, json};

    const FILE: &str = r#"{"animations": {
        "animation.a.rest": {"loop": true, "bones": {"leg": {"rotation": ["10 - this", 0, 0], "position": [0, 1, 0]}}},
        "animation.a.walk": {"loop": true, "bones": {"leg": {"rotation": [20, 0, 0], "scale": 3}}},
        "animation.a.jump": {"animation_length": 1, "bones": {"leg": {"position": {"0": [0, 0, 0], "1": [0, 8, 0]}}}}},
        "animation_controllers": {"controller.animation.a.all": {"initial_state": "down", "states": {
            "up": {"animations": ["jump"], "transitions": [{"down": "q.all_animations_finished"}]},
            "down": {"animations": [{"walk": "v.half"}], "blend_transition": 0.5, "transitions": [{"up": "q.is_jumping"}]}}}}}"#;

    fn mix(entity: &str) -> (Mix, Vec<Animation>, Scripts) {
        let file = json::parse(FILE).unwrap();
        let entity = json::parse(entity).unwrap();
        let names = [
            ("rest", "animation.a.rest"),
            ("walk", "animation.a.walk"),
            ("jump", "animation.a.jump"),
        ];
        let animations: Vec<Animation> = names
            .iter()
            .map(|(_, id)| animation::find(&file, id).unwrap())
            .collect();
        let mut all: Vec<Named> = names
            .iter()
            .enumerate()
            .map(|(i, (name, id))| Named {
                name,
                id,
                animation: Some(i),
                controller: None,
            })
            .collect();
        all.push(Named {
            name: "ctrl",
            id: "controller.animation.a.all",
            animation: None,
            controller: file
                .get("animation_controllers")
                .unwrap()
                .get("controller.animation.a.all"),
        });
        let scripts = Scripts::read(&entity);
        let mut mix = Mix::read(&entity, &all).unwrap();
        mix.learn(&animations.iter().collect::<Vec<_>>(), &scripts);
        (mix, animations, scripts)
    }

    const NEW: &str = r#"{"minecraft:client_entity": {"description": {"scripts": {"initialize": ["v.half = 0.5;"],
        "pre_animation": ["v.times = v.times + q.delta_time;"], "animate": ["rest", {"ctrl": "1"}, {"gone": "1"}]}}}}"#;

    #[test]
    fn what_plays_at_once_adds_up() {
        let (mut mix, a, scripts) = mix(NEW);
        let a: Vec<&Animation> = a.iter().collect();
        let one = ([0.0; 3], [90.0, 0.0, 0.0]);
        let rest: Bones = std::sync::Arc::new(HashMap::from([("leg".to_string(), one)]));
        assert_eq!(mix.asks(), [("query.is_jumping".to_string(), 0.0)]);
        let leg = mix.pose(0.0, &a, &scripts, &rest)["leg"];
        // set to 10 from 90, and half of a walk over it
        assert_eq!(leg.rotation, [-70.0, 0.0, 0.0]);
        assert_eq!((leg.position, leg.scale), ([0.0, 1.0, 0.0], [2.0; 3]));
        // half way from one state to another, a quarter of a second later
        mix.say("query.is_jumping", 1.0);
        mix.pose(0.05, &a, &scripts, &rest);
        mix.say("query.is_jumping", 0.0);
        let leg = mix.pose(0.3, &a, &scripts, &rest)["leg"];
        assert!((leg.rotation[0] - -75.0).abs() < 1e-6, "{leg:?}");
        assert!((leg.position[1] - 2.0).abs() < 1e-6, "{leg:?}");
        // and back when it ends
        let leg = mix.pose(1.2, &a, &scripts, &rest)["leg"];
        assert_eq!(leg.position, [0.0, 1.0, 0.0]);
        let kept = mix.running.as_ref().unwrap().variables["variable.times"];
        assert!((kept - 1.2).abs() < 1e-6, "{kept}");
        // what was before is another time
        assert_eq!(
            mix.pose(0.0, &a, &scripts, &rest)["leg"].rotation,
            [-70.0, 0.0, 0.0]
        );
    }

    #[test]
    fn an_old_entity_plays_all_its_controllers() {
        let old = r#"{"minecraft:client_entity": {"description": {"animation_controllers":
            [{"move": "controller.animation.a.all"}, {"x": "controller.gone"}]}}}"#;
        let (mut mix, a, scripts) = mix(old);
        let a: Vec<&Animation> = a.iter().collect();
        // nobody said how much: none
        assert!(mix.pose(0.0, &a, &scripts, &Bones::default()).is_empty());
        let none = json::parse(r#"{"minecraft:client_entity": {"description": {}}}"#).unwrap();
        assert!(Mix::read(&none, &[]).is_none());
    }
}
