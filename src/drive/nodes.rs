//! Узлы Lua: граф отдельно от ObjContainer, TTL и RemoveIfFree из SceneGraph::Update.
use super::*;

struct Runtime {
    model: Option<usize>,
    effect: Option<u64>,
    solids: Vec<physics::ColliderHandle>,
    frames: u32,
}

#[derive(Default)]
pub(super) struct Nodes { live: std::collections::BTreeMap<u64, Runtime>, hidden: HashSet<usize> }

impl Nodes {
    pub fn sync(&mut self, game: &Game, renderer: &mut Renderer, physics: &mut physics::Physics, sh: &mut Shared) {
        let now = sh.world.clock;
        for &p in &sh.graph.hidden_placements {
            if self.hidden.insert(p) { renderer.set_placement(p, Mat4::from_scale(Vec3::ZERO)); physics.remove_placement(p); }
        }
        for &p in &sh.graph.hidden_particles { renderer.remove_world_particle(p); }
        sh.graph.nodes.retain(|id, n| {
            if n.expires.is_some_and(|at| at < now) { return false }
            let Some(r) = self.live.get(id) else { return true };
            // SceneGraph спрашивает IsFree только у потомков: модель без детей уйдёт сразу.
            !(n.remove_if_free && r.frames >= 2 && r.effect.is_none_or(|k| renderer.node_particles_free(k))
                && r.model.is_none_or(|h| renderer.dynamic_children_free(h))
                && (!renderer.collect_effects || n.sound_keys.is_empty() || n.sound_live == Some(false)))
        });
        let gone: Vec<_> = self.live.keys().filter(|id| !sh.graph.nodes.contains_key(id)).copied().collect();
        for id in gone {
            let r = self.live.remove(&id).unwrap();
            if let Some(h) = r.model { renderer.release_dynamic(h); }
            if let Some(k) = r.effect { renderer.remove_node(k); }
            physics.remove_colliders(&r.solids);
        }
        for (&id, n) in &mut sh.graph.nodes {
            if !n.spawn { continue }
            let r = self.live.entry(id).or_insert_with(|| {
                let at = Mat4::from_rotation_translation(n.rot, n.pos);
                if n.class == "SgGameUnitNode" {
                    let model = renderer.add_dynamic(game, &n.model);
                    if let Some(h) = model { renderer.set_dynamic(h, at); renderer.set_dynamic_action(game, h, 0, true); }
                    let solids = physics.add_switchable_solid(game, &n.model, at);
                    Runtime { model, effect: None, solids, frames: 0 }
                } else {
                    let key = renderer.start_script_node(game, &n.model, at);
                    n.sound_keys = vec![key];
                    Runtime { model: None, effect: Some(key), solids: Vec::new(), frames: 0 }
                }
            });
            if let Some(h) = r.model { n.sound_keys = renderer.dynamic_effect_keys(h); }
            r.frames += 1;
        }
    }
}
