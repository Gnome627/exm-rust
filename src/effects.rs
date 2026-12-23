//! Эффекты (`effects.xml`, `Prefabs`): заготовки узлов сцены `ET_*` — частицы и источники звука
//! (`SgSoundSourceNode`). Эффект рождается в мире (`PhysicBody::CreateEffectNode`: взрыв, искры удара, всплеск) или
//! висит на точке модели, пока идёт действие (`<action><lp effect_id=…/>` в `animmodels.xml`, `ModelEffectList`:
//! вспышка и звук выстрела орудия на `LP_FIRE01` действия `MOVE1`). Игра отдаёт события эффектов (`Event`); звук
//! играет их источники звука, частицы — дело рендера.

use crate::formats::xml;
use crate::game::Game;
use glam::Vec3;

#[derive(Clone, Debug)]
pub struct ParticleNode {
    pub id: String,
    pub opaque: bool,
    pub scale: Vec3,
}

/// SgNode::ReadFromXml считает нулевой X отсутствующим масштабом.
pub fn node_scale(n: &xml::Element) -> Vec3 {
    match n.attr_floats("scale").as_deref() {
        Some(&[x, y, z, ..]) if x != 0.0 => Vec3::new(x, y, z),
        _ => Vec3::ONE,
    }
}
use std::collections::HashMap;

/// Источник звука заготовки: звук `sounds.xml` и петля (`looped`, по умолчанию 1).
#[derive(Clone, Debug)]
pub struct SoundNode {
    pub id: String,
    pub looped: bool,
}

/// Заготовка эффекта: источники звука (сама заготовка или её потомки). У `multi="true"` — варианты, каждый раз
/// случайный (`CWorld::CreatePrefabsNode`: `rand() % n`).
#[derive(Clone, Debug, Default)]
pub struct Prefab {
    pub variants: Vec<Vec<SoundNode>>,
    /// Системы частиц вариантов (`SgParticlesNode`: `id` сервера частиц) и узел ли это `SgParticlesOpaqueNode`.
    pub particles: Vec<Vec<ParticleNode>>,
    /// Источники света вариантов: точечный свет (`SgPointLightSourceNode`, `id` в `LightsServer`) или прожектор
    /// (`SgProjectorNode`, `id` в `ProjectorsServer`; `true`) — фары машин на `LP_PROJECTOR`.
    pub lights: Vec<Vec<(String, bool)>>,
}

impl Prefab {
    /// Источники света варианта по случайному числу `r` (тот же вариант, что у частиц).
    pub fn light_ids(&self, r: u32) -> &[(String, bool)] {
        if self.lights.is_empty() {
            return &[];
        }
        &self.lights[r as usize % self.lights.len()]
    }

    /// Источники звука варианта по случайному числу `r`.
    /// Системы частиц варианта по случайному числу `r`.
    pub fn particle_ids(&self, r: u32) -> &[ParticleNode] {
        if self.particles.is_empty() {
            return &[];
        }
        &self.particles[r as usize % self.particles.len()]
    }

    pub fn sounds(&self, r: u32) -> &[SoundNode] {
        if self.variants.is_empty() {
            return &[];
        }
        &self.variants[r as usize % self.variants.len()]
    }
}

/// Эффект на точке действия модели (`DynamicModel::auxEffectDesc`).
#[derive(Clone, Debug, PartialEq)]
pub struct LpEffect {
    pub lp: String,
    pub effect: String,
    /// `restartOnAnimationChange`: при новом запуске того же действия источники начинают заново.
    pub restart: bool,
    /// `ImmediateRemove` (по умолчанию 1): по концу действия убирается сразу, иначе источники доигрывают.
    pub immediate: bool,
}

/// Событие эффекта: номер эффекта — свой у игры.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Эффект родился в точке (`CreateServerControlledNode`).
    Start { key: u64, effect: String, at: Vec3 },
    /// Эффект висит на подвижной модели и переехал.
    Move { key: u64, at: Vec3 },
    /// Привязка сохраняется и при `CanBeFree`, пока звук доигрывает.
    Attach { key: u64, owner: usize, local: glam::Mat4 },
    /// Новая поза родителя; `None` оставляет доигрывающие узлы на последнем месте.
    Parent { owner: usize, world: Option<glam::Mat4> },
    /// Источники эффекта начинают заново (`SgNode::Restart` у потомков).
    Restart { key: u64 },
    /// Эффект уходит: сразу (`RemoveNode`) или доиграв (`CanBeFree`: у звука из частей — последняя часть).
    Stop { key: u64, immediate: bool },
    /// Громкость звуков узла (0…1): сила дождя при смене погоды (№279).
    Volume { key: u64, volume: f32 },
}

pub struct Library {
    prefabs: HashMap<String, Prefab>,
    /// Модель → эффекты точек по номеру действия.
    actions: HashMap<String, Vec<Vec<LpEffect>>>,
}

impl Library {
    pub fn load(game: &Game) -> Library {
        let mut prefabs = HashMap::new();
        if let Ok(doc) = xml::load(&game.root.join("data/models/effects.xml")) {
            for n in doc.children_named("Node") {
                let Some(name) = n.attr("name") else { continue };
                let multi = n.attr("multi").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"));
                let mut p = Prefab::default();
                let mut add = |node: &xml::Element| {
                    let mut v = Vec::new();
                    collect_sounds(node, &mut v);
                    p.variants.push(v);
                    let mut ps = Vec::new();
                    collect_particles(node, if multi { node_scale(n) } else { Vec3::ONE }, &mut ps);
                    p.particles.push(ps);
                    let mut ls = Vec::new();
                    collect_lights(node, &mut ls);
                    p.lights.push(ls);
                };
                if multi {
                    for c in n.children_named("Node") {
                        add(c);
                    }
                } else {
                    add(n);
                }
                // Повтор имени: берётся последняя заготовка (`fxRemap[name] = i`).
                prefabs.insert(name.trim().to_ascii_uppercase(), p);
            }
        }
        let mut actions: HashMap<String, Vec<Vec<LpEffect>>> = HashMap::new();
        if let Ok(doc) = xml::load(&game.root.join("data/models/animmodels.xml")) {
            for m in doc.children_named("model") {
                let Some(id) = m.attr("id") else { continue };
                let id = id.trim().to_ascii_lowercase();
                if actions.contains_key(&id) {
                    continue;
                }
                let mut list = vec![Vec::new(); crate::anim::ACTIONS.len()];
                let mut any = false;
                for a in m.children_named("action") {
                    let Some(i) = crate::anim::ACTIONS.iter().position(|&n| Some(n) == a.attr("name").map(str::trim)) else { continue };
                    for lp in a.children_named("lp") {
                        let (Some(name), Some(effect)) = (lp.attr("id"), lp.attr("effect_id")) else { continue };
                        let int = |k: &str, d: i32| lp.attr(k).and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(d);
                        list[i].push(LpEffect { lp: name.trim().to_string(), effect: effect.trim().to_string(), restart: int("restartOnAnimationChange", 0) == 1, immediate: int("ImmediateRemove", 1) == 1 });
                        any = true;
                    }
                }
                if any {
                    actions.insert(id, list);
                }
            }
        }
        Library { prefabs, actions }
    }

    pub fn prefab(&self, name: &str) -> Option<&Prefab> {
        self.prefabs.get(&name.trim().to_ascii_uppercase())
    }

    /// Эффекты точек действия модели, по точке и эффекту (`StableSortEffects`).
    pub fn action_effects(&self, model: &str, action: usize) -> Vec<LpEffect> {
        let mut v = self.actions.get(&model.to_ascii_lowercase()).and_then(|a| a.get(action)).cloned().unwrap_or_default();
        v.sort_by(|a, b| (&a.lp, &a.effect).cmp(&(&b.lp, &b.effect)));
        v
    }
}

/// Системы частиц в заготовке: сам узел и потомки (`SgParticlesNode` и его подкласс `SgParticlesOpaqueNode` —
/// кольца взрывов на земле, их граф рисует в непрозрачном проходе).
fn collect_particles(n: &xml::Element, parent: Vec3, out: &mut Vec<ParticleNode>) {
    let scale = parent * node_scale(n);
    let class = n.attr("class").map(str::trim);
    if matches!(class, Some("SgParticlesNode" | "SgParticlesOpaqueNode")) {
        if let Some(id) = n.attr("id") {
            out.push(ParticleNode { id: id.trim().to_string(), opaque: class == Some("SgParticlesOpaqueNode"), scale });
        }
    }
    for c in n.children_named("Node") {
        collect_particles(c, scale, out);
    }
}

/// Источники света в заготовке: сам узел и потомки (`SgPointLightSourceNode`, `SgProjectorNode` — `true`).
fn collect_lights(n: &xml::Element, out: &mut Vec<(String, bool)>) {
    let class = n.attr("class").map(str::trim);
    if matches!(class, Some("SgPointLightSourceNode" | "SgProjectorNode")) {
        if let Some(id) = n.attr("id") {
            out.push((id.trim().to_string(), class == Some("SgProjectorNode")));
        }
    }
    for c in n.children_named("Node") {
        collect_lights(c, out);
    }
}

/// Источники звука в заготовке: сам узел и все потомки (`class="SgSoundSourceNode"`).
fn collect_sounds(n: &xml::Element, out: &mut Vec<SoundNode>) {
    if n.attr("class").map(str::trim) == Some("SgSoundSourceNode") {
        if let Some(id) = n.attr("id") {
            let looped = n.attr("looped").and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(1) != 0;
            out.push(SoundNode { id: id.trim().to_string(), looped });
        }
    }
    for c in n.children_named("Node") {
        collect_sounds(c, out);
    }
}

/// Эффекты на точках одной подвижной модели (`ModelEffectList::m_curEffectList`): точка, описание, номер эффекта.
#[derive(Clone, Debug, Default)]
pub struct ModelEffects {
    pub current: Vec<(LpEffect, u64)>,
    /// Подавленные точки части (`VehiclePart::DefineSuppressedLPs`, свойство 8714): эффекты на них не рождаются;
    /// `None` — не часть машины, подавления нет.
    pub suppressed: Option<std::collections::HashSet<String>>,
    /// Действия эффектов, по которым собраны эффекты (для пересборки — 8715).
    pub actions: Vec<usize>,
}

impl ModelEffects {
    /// `adjustModelEffects`: к эффектам нового действия — общие остаются (с перезапуском, если так описано), лишние
    /// уходят, новые рождаются на `at(точка)`.
    pub fn adjust(&mut self, new: Vec<LpEffect>, next_key: &mut u64, at: impl Fn(&str) -> Vec3, events: &mut Vec<Event>) {
        let mut old = std::mem::take(&mut self.current);
        let mut out = Vec::with_capacity(new.len());
        for e in new {
            if let Some(i) = old.iter().position(|(o, _)| o.lp == e.lp && o.effect == e.effect) {
                let (o, key) = old.remove(i);
                if o.restart {
                    events.push(Event::Restart { key });
                }
                out.push((e, key));
            } else {
                let key = *next_key;
                *next_key += 1;
                events.push(Event::Start { key, effect: e.effect.clone(), at: at(&e.lp) });
                out.push((e, key));
            }
        }
        for (o, key) in old {
            events.push(Event::Stop { key, immediate: o.immediate });
        }
        self.current = out;
    }

    /// Модель ушла: все эффекты сразу.
    pub fn clear(&mut self, events: &mut Vec<Event>) {
        for (_, key) in self.current.drain(..) {
            events.push(Event::Stop { key, immediate: true });
        }
        self.suppressed = None;
        self.actions.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particle_scale_is_inherited_per_branch() {
        let root = xml::parse(r#"<Node scale="3 3 3">
            <Node class="SgParticlesNode" id="fire" scale="0.5 0.5 0.5"/>
            <Node class="SgParticlesOpaqueNode" id="ring"/>
            <Node class="SgParticlesNode" id="smoke" scale="0 0 0"/>
        </Node>"#).unwrap();
        let mut nodes = Vec::new();
        collect_particles(&root, Vec3::ONE, &mut nodes);
        assert_eq!(nodes.iter().map(|n| n.scale).collect::<Vec<_>>(),
            [Vec3::splat(1.5), Vec3::splat(3.0), Vec3::splat(3.0)]);
        assert!(nodes[1].opaque);
    }

    /// Выстрел орудия: звук на `LP_FIRE01` действия `MOVE1`; смена на `STAND1` гасит его, повтор — перезапуск.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn gun_fire_effects() {
        let game = Game::open(crate::test_snapshot()).expect("игра");
        let lib = Library::load(&game);
        let fire = lib.prefab("ET_PS_BUMBLEBEE_FIRE").expect("эффект");
        assert_eq!(fire.sounds(0).len(), 1);
        assert_eq!(fire.sounds(0)[0].id, "S_SHOOTING_BUMBLEBEE");
        assert!(!fire.sounds(0)[0].looped);
        // Звук мотора — сама заготовка, по умолчанию с петлёй.
        let engine = lib.prefab("ET_S_ENGINE_SMALL_1_HIGH").expect("мотор");
        assert!(engine.sounds(0)[0].looped);
        // Повтор имени — последняя (только частицы); у `multi` — несколько вариантов.
        assert!(lib.prefab("ET_PS_VEHICLESPARKLE").unwrap().sounds(0).is_empty());
        assert!(lib.prefab("ET_PS_WOODVEHICLEHIT").unwrap().variants.len() > 1);
        // Источники света: прожектор фар на `LP_PROJECTOR`, точечный свет с бликом линзы.
        assert_eq!(lib.prefab("ET_PS_PROJECTOR_TANK").unwrap().light_ids(0), &[("PS_PROJECTOR".to_string(), true)]);
        let lens = lib.prefab("ET_LS_LIGHT_YELLOW_LENS").unwrap();
        assert_eq!(lens.light_ids(0), &[("LS_LIGHT_YELLOW".to_string(), false)]);
        assert_eq!(lens.particle_ids(0).len(), 1);
        assert!(lib.prefab("ET_PS_BUMBLEBEE_FIRE").unwrap().light_ids(0).is_empty());
        let mv = lib.action_effects("bumblebee01gun", crate::anim::MOVE1);
        assert!(mv.iter().any(|e| e.lp == "LP_FIRE01" && e.effect == "ET_PS_BUMBLEBEE_FIRE" && e.restart && !e.immediate));
        let mut m = ModelEffects::default();
        let (mut key, mut ev) = (1, Vec::new());
        m.adjust(mv.clone(), &mut key, |_| Vec3::ZERO, &mut ev);
        assert_eq!(ev.iter().filter(|e| matches!(e, Event::Start { .. })).count(), mv.len());
        ev.clear();
        m.adjust(mv.clone(), &mut key, |_| Vec3::ZERO, &mut ev);
        assert_eq!(ev.iter().filter(|e| matches!(e, Event::Restart { .. })).count(), mv.len());
        ev.clear();
        m.adjust(lib.action_effects("bumblebee01gun", crate::anim::STAND1), &mut key, |_| Vec3::ZERO, &mut ev);
        assert!(ev.iter().any(|e| matches!(e, Event::Stop { immediate: false, .. })));
    }
}
