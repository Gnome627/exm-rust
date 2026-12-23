//! Узлы графа не являются Obj: свой срок жизни, имена и ссылки Lua, без записи в сцену сейва.
use super::*;

pub(crate) struct Node {
    pub name: String,
    pub model: String,
    pub class: String,
    pub pos: Vec3,
    pub rot: Quat,
    pub expires: Option<f64>,
    pub remove_if_free: bool,
    pub sound_live: Option<bool>,
    pub sound_keys: Vec<u64>,
    pub spawn: bool,
    pub children: Vec<u64>,
    pub placement: Option<usize>,
    pub world_sound: Option<usize>,
    pub world_particle: Option<usize>,
}

#[derive(Default)]
pub(crate) struct Graph {
    pub nodes: BTreeMap<u64, Node>,
    pub models: HashMap<String, String>,
    pub hidden_placements: HashSet<usize>,
    pub hidden_sounds: HashSet<usize>,
    pub hidden_particles: HashSet<usize>,
    root: Option<u64>,
    next: u64,
}

impl Graph {
    pub fn load(root: &Path, map: &Path) -> Self {
        let mut g = Self::default();
        if let Ok(doc) = xml::load(&root.join("data/models/animmodels.xml")) {
            for m in doc.children_named("model") {
                if let Some(id) = m.attr("id") { g.models.entry(id.to_ascii_lowercase()).or_insert("SgGameUnitNode".into()); }
            }
        }
        if let Ok(doc) = xml::load(&root.join("data/models/effects.xml")) {
            for m in doc.children_named("Node") {
                if let Some(id) = m.attr("name") { g.models.insert(id.to_ascii_lowercase(), "SgNode".into()); }
            }
        }
        for path in [root.join("data/models/commonservers.xml"), crate::level::map_file(map, "servers.xml")] {
            if let Ok(doc) = xml::load(&path) {
                for server in std::iter::once(&doc).chain(doc.children.iter()) {
                    let class = match server.name.as_str() {
                        "LightsServer" => "SgPointLightSourceNode", "ProjectorsServer" => "SgProjectorNode",
                        "SpritesServer" => "SgSpriteNode", _ => continue,
                    };
                    for m in server.children_named("Item") {
                        if let Some(id) = m.attr("id") { g.models.entry(id.to_ascii_lowercase()).or_insert(class.into()); }
                    }
                }
            }
        }
        if let Ok(world) = xml::load(&crate::level::MapFiles::of(map).dir.join("world.xml")) {
            fn visit(g: &mut Graph, node: &xml::Element, counts: &mut [usize; 3]) -> u64 {
                let class = node.attr("class").unwrap_or("SgNode").to_string();
                let model = node.attr("id").unwrap_or("").to_ascii_lowercase();
                let v = node.attr_floats("org").unwrap_or_default();
                let pos = if v.len() >= 3 { Vec3::new(v[0], v[1], v[2]) } else { Vec3::ZERO };
                let mut index = |which: usize, yes: bool| if yes { let i = counts[which]; counts[which] += 1; Some(i) } else { None };
                let placement = index(0, matches!(class.as_str(), "SgAnimatedModelNode" | "SgGameUnitNode" | "SgStaticModelNode") && g.models.contains_key(&model));
                let sound = index(1, class == "SgSoundSourceNode" && node.attr("id").is_some());
                let particle = index(2, matches!(class.as_str(), "SgParticlesNode" | "SgParticlesOpaqueNode") && node.attr("id").is_some());
                let id = g.add(Node { name: node.attr("name").unwrap_or("").into(), model, class, pos,
                    rot: crate::level::parse_rot(node.attr_floats("rot")), expires: None, remove_if_free: false,
                    sound_live: None, sound_keys: Vec::new(), spawn: false, children: Vec::new(),
                    placement, world_sound: sound, world_particle: particle });
                let children = node.children_named("Node").map(|n| visit(g, n, counts)).collect();
                g.nodes.get_mut(&id).unwrap().children = children;
                id
            }
            g.root = Some(visit(&mut g, &world, &mut [0; 3]));
        }
        g
    }

    pub fn change_map(&mut self, root: &Path, map: &Path) {
        let next = self.next;
        *self = Self::load(root, map);
        self.next += next;
        self.root = self.root.map(|id| id + next);
        let nodes = std::mem::take(&mut self.nodes);
        self.nodes = nodes.into_iter().map(|(id, mut n)| { for c in &mut n.children { *c += next; } (id + next, n) }).collect();
        // Старая Lua-ссылка не должна указывать на новый узел другой карты.
    }

    fn add(&mut self, node: Node) -> u64 {
        self.next += 1;
        self.nodes.insert(self.next, node);
        self.next
    }

    fn remove(&mut self, id: u64) -> bool {
        let Some(n) = self.nodes.remove(&id) else { return false };
        if let Some(p) = n.placement { self.hidden_placements.insert(p); }
        if let Some(s) = n.world_sound { self.hidden_sounds.insert(s); }
        if let Some(p) = n.world_particle { self.hidden_particles.insert(p); }
        for child in n.children { self.remove(child); }
        true
    }
}

#[derive(Clone, Copy)]
struct NodeHandle(u64);
impl UserData for NodeHandle {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("GetOrigin", |lua, h, ()| {
            let s = shared(lua);
            let sh = s.borrow();
            let n = sh.graph.nodes.get(&h.0).ok_or_else(|| mlua::Error::runtime("SgNode was removed"))?;
            vector(lua, n.pos)
        });
        m.add_method("GetName", |lua, h, ()| Ok(shared(lua).borrow().graph.nodes.get(&h.0).map(|n| n.name.clone())));
        m.add_method("GetClassName", |lua, h, ()| Ok(shared(lua).borrow().graph.nodes.get(&h.0).map(|n| n.class.clone())));
        m.add_method("GetRefCount", |_, _, ()| Ok(0));
        m.add_method("IsKindOf", |lua, h, name: String| Ok(flag(shared(lua).borrow().graph.nodes.get(&h.0).is_some_and(|n| api::is_kind_of(&n.class, &name)))));
        m.add_meta_method(MetaMethod::Eq, |_, h, other: AnyUserData| Ok(other.borrow::<NodeHandle>().is_ok_and(|o| o.0 == h.0)));
    }
}

pub(super) fn install(lua: &Lua, g: &Table) -> mlua::Result<()> {
    for (name, ttl) in [("CreateNodeTTLed", true), ("CreateNodeInsertedInRemove", false)] {
        g.set(name, lua.create_function(move |lua, args: Variadic<Value>| {
            let [Value::String(model), pos, rot, lifetime, rest @ ..] = args.as_slice() else { return Ok(Value::Nil) };
            let Some(pos) = read_vector(pos) else { return Ok(Value::Nil) };
            if !matches!(rot, Value::UserData(q) if q.is::<math_api::Quaternion>()) && !matches!(rot, Value::Table(t) if t.contains_key("w")?) { return Ok(Value::Nil) }
            if ttl && !matches!(lifetime, Value::Integer(_) | Value::Number(_)) { return Ok(Value::Nil) }
            let s = shared(lua);
            let mut sh = s.borrow_mut();
            let model = text(&model.as_bytes()).to_ascii_lowercase();
            let Some(class) = sh.graph.models.get(&model).cloned() else { return Ok(Value::Nil) };
            let name = rest.first().and_then(|v| if let Value::String(s) = v { Some(text(&s.as_bytes())) } else { None }).unwrap_or_default();
            let millis = num(lifetime) as i32;
            let expires = (ttl && millis > 0).then_some(sh.world.clock + millis as f64 * 0.001);
            let id = sh.graph.add(Node { name, model, class, pos, rot: read_quat(rot), expires,
                remove_if_free: !ttl && matches!(lifetime, Value::Boolean(_) | Value::Integer(_) | Value::Number(_)) && truthy(lifetime),
                sound_live: None, sound_keys: Vec::new(), spawn: true, children: Vec::new(), placement: None, world_sound: None, world_particle: None });
            if let Some(root) = sh.graph.root { if let Some(root) = sh.graph.nodes.get_mut(&root) { root.children.push(id); } }
            lua.create_userdata(NodeHandle(id)).map(Value::UserData)
        })?)?;
    }
    g.set("GetNodeByName", lua.create_function(|lua, name: mlua::String| {
        let name = text(&name.as_bytes());
        let id = shared(lua).borrow().graph.nodes.iter().find(|(_, n)| n.name == name).map(|(id, _)| *id);
        id.map_or(Ok(Value::Nil), |id| lua.create_userdata(NodeHandle(id)).map(Value::UserData))
    })?)?;
    g.set("RemoveNode", lua.create_function(|lua, value: Value| {
        let Value::UserData(h) = value else { return Ok(0) };
        let Ok(h) = h.borrow::<NodeHandle>() else { return Ok(0) };
        Ok(shared(lua).borrow_mut().graph.remove(h.0) as i32)
    })?)?;
    Ok(())
}
