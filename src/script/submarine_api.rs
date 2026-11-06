//! Подлодка: прибытие к порту, открытие платформы и посадка игрока, submarine.cpp оригинала.
use super::*;
use crate::cinematic::{Event, PathState};

#[derive(Clone, Debug)]
pub(crate) struct Props {
    pub(crate) speed: f32, pub(crate) acceleration: f32, pub(crate) vehicle_speed: f32,
    pub(crate) offset: Vec3, pub(crate) open_time: f32,
}
impl Props {
    pub fn load(game: &crate::game::Game, proto: &str) -> Self {
        let model_name = game.prototype_model(proto).unwrap_or("");
        let model = game.model_file(model_name).and_then(|p| crate::formats::gam::Model::load(&p).ok());
        let frame_ms = if model_name.eq_ignore_ascii_case("submarina") { 10 } else { game.prototype_f32(proto, "PlatformOpenFps").unwrap_or(2.0) as i32 };
        let offset = model.as_ref().and_then(|m| m.load_point("LP_PART01")).map_or(Vec3::ZERO, |m| m.w_axis.truncate());
        let open_time = model.as_ref().map_or(0.0, |m| {
            let clips = crate::anim::Clips::new(m);
            usize::try_from(clips.remap[1]).ok().and_then(|i| m.animations.get(i)).map_or(0.0, |a| frame_ms as f32 * (a.frames as i32 - 1).max(0) as f32 * 0.001)
        });
        Self { speed: game.prototype_f32(proto, "MaxLinearVelocity").unwrap_or(0.0) / 3.6,
            acceleration: game.prototype_f32(proto, "LinearAcceleration").unwrap_or(0.0),
            vehicle_speed: game.prototype_f32(proto, "VehicleMaxSpeed").unwrap_or(72.0) / 3.6, offset, open_time }
    }
}

pub(crate) struct Submarine {
    pub place: Vec3, pub port: Vec3,
    direction: Vec3, target: Vec3, velocity: Vec3,
    props: Props, path: crate::towns::CinematicPath,
    map: String, location: String, angle: i32,
    state: u8, time: f32, subscribed: bool, opening_seq: u64,
}

pub(super) fn ensure(sh: &mut Shared) {
    let ids: Vec<_> = sh.world.entities.iter().filter(|e| e.alive && e.class == "Submarine" && !sh.submarines.contains_key(&e.id)).map(|e| e.id).collect();
    for id in ids {
        let e = sh.world.get(id).unwrap();
        let Some(props) = sh.world.submarine_prototypes.get(&e.prototype.to_ascii_lowercase()).cloned() else { continue };
        let node = sh.world.src.get(&id);
        let vec = |name| node.and_then(|n| n.attr_floats(name)).filter(|v| v.len() >= 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
        let (place, port) = (vec("PlacePosition"), vec("PortPosition"));
        let direction = (port - place).normalize_or_zero();
        let rot = Quat::from_rotation_y(direction.x.atan2(direction.z));
        let target = port - rot * props.offset;
        let sub = Submarine { place, port, direction, target, velocity: Vec3::ZERO, props,
            path: crate::towns::CinematicPath::read(node.and_then(|n| n.child("EntryPath"))),
            map: node.and_then(|n| n.attr("NextMap")).unwrap_or("").into(),
            location: node.and_then(|n| n.attr("NextMapLocation")).unwrap_or("").into(),
            angle: node.and_then(|n| n.attr("NextMapAngle")).and_then(|a| a.parse().ok()).unwrap_or(-1),
            state: 0, time: 0.0, subscribed: false, opening_seq: 0 };
        sh.submarines.insert(id, sub);
        if !sh.world.created.contains(&id) { sh.world.created.push(id); }
        init(sh, id);
    }
}

fn init(sh: &mut Shared, id: i32) {
    let Some(sub) = sh.submarines.get_mut(&id) else { return };
    sub.state = 0;
    let rot = Quat::from_rotation_y(sub.direction.x.atan2(sub.direction.z));
    if let Some(e) = sh.world.get_mut(id) { e.pos = sub.place; e.rot = rot; }
    sh.world.commands.extend([Command::SetPosition(id, sub.place), Command::SetRotation(id, rot), Command::NodeAction(id, 0, true)]);
}

fn start(sh: &mut Shared, id: i32) {
    let Some(vehicle) = sh.world.player_vehicle() else { return };
    let Some(sub) = sh.submarines.get_mut(&id) else { return };
    let cam = sh.cine.cam.pos;
    let points: Vec<_> = if sub.path.camera.is_empty() { vec![cam] } else { sub.path.camera.iter().map(|p| *p + sub.port).collect() };
    sh.cine.load_defaults();
    sh.cine.change_mode(true);
    sh.cine.cur.flags = 1;
    sh.cine.cur.look_to = true;
    sh.cine.cur.look_at_id = id;
    sh.cine.cur.wait_when_stop = true;
    sh.cine.set_camera_states(points.into_iter().map(|point| PathState { point, ..Default::default() }).collect());
    sh.cine.play(10.0);
    let point = sh.world.get(vehicle).map_or(Vec3::Y * 25.0, |e| e.pos + Vec3::Y * 25.0);
    sh.cine.cur.flags = 2;
    sh.cine.cur.look_at_id = vehicle;
    sh.cine.set_camera_states(vec![PathState { point, ..Default::default() }]);
    sh.cine.play(10.0);
    sh.cine.start();
    sh.world.commands.extend([Command::NodeAction(id, 0, true), Command::HandBrake(vehicle)]);
    sub.state = 1;
    sub.subscribed = true;
}

pub(super) fn update(sh: &mut Shared, dt: f32, events: &[(String, i32)]) {
    ensure(sh);
    let Some(vehicle) = sh.world.player_vehicle() else { return };
    let ids: Vec<_> = sh.submarines.keys().copied().collect();
    for id in ids {
        if !sh.world.get(id).is_some_and(|e| e.alive) { sh.submarines.remove(&id); continue }
        let sub = sh.submarines.get_mut(&id).unwrap();
        let skip = sub.subscribed && sh.cine_events.iter().any(|e| matches!(e, Event::End | Event::Skip));
        let aboard = sub.state == 3 && events.iter().any(|(e, sender)| e == "GE_TARGET_REACHED" && *sender == vehicle);
        if (skip || aboard) && !sub.map.is_empty() && !sub.location.is_empty() {
            sh.world.speeds.entry(vehicle).or_default().limit = None;
            sh.passage = Some(Passage { map: sub.map.clone(), location: sub.location.clone(), angle: sub.angle, immediate: skip, fading: 0.0, initiator: None });
        }
        if dt <= 0.0 { continue }
        if sub.state == 1 {
            let pos = sh.world.get(id).unwrap().pos;
            let delta = sub.target - pos;
            let dir = delta.normalize_or_zero();
            let (reached, step, velocity) = crate::bosses::smooth_accelerated(dt, delta.length(), 0.0, sub.velocity.dot(dir), sub.props.acceleration, sub.props.speed);
            sub.velocity = dir * velocity;
            let pos = pos + dir * step;
            sh.world.get_mut(id).unwrap().pos = pos;
            sh.world.velocities.insert(id, sub.velocity);
            sh.world.commands.push(Command::SetPosition(id, pos));
            if reached {
                sub.velocity = Vec3::ZERO; sub.state = 2; sub.time = sub.props.open_time;
                sub.opening_seq = sh.world.node_action_seq.get(&id).copied().unwrap_or(0) + 1;
                sh.world.commands.push(Command::NodeAction(id, 1, true));
            }
        } else if sub.state == 2 {
            sub.time -= dt;
            let finished = match sh.world.node_actions.get(&id) {
                Some(None) => sh.world.node_action_seq.get(&id).copied().unwrap_or(0) >= sub.opening_seq,
                Some(_) => false,
                None => sub.time <= 0.0,
            };
            if !finished { continue }
            sub.state = 3;
            sh.cine.start();
            let mut points = sub.path.vehicle.clone();
            if points.is_empty() {
                let pos = sh.world.get(vehicle).unwrap().pos;
                points.push(glam::Vec2::new(pos.x, pos.z));
                let pos = sub.port + sub.direction * 30.0;
                points.push(glam::Vec2::new(pos.x, pos.z));
            }
            points.push(glam::Vec2::new(sub.port.x, sub.port.z));
            sh.world.commands.push(Command::ExternalPath(vehicle, points));
            sh.world.speeds.entry(vehicle).or_default().limit = Some(sub.props.vehicle_speed);
            sh.world.raise("GE_TARGET_REACHED", id);
        }
    }
}

pub(super) fn method(lua: &Lua, handle: &Handle, key: &str) -> mlua::Result<Option<Function>> {
    let Handle::Entity(id) = handle else { return Ok(None) };
    let id = *id;
    if !shared(lua).borrow().world.get(id).is_some_and(|e| e.class == "Submarine") { return Ok(None) }
    if matches!(key, "GetProperty" | "SetProperty") {
        let set = key == "SetProperty";
        return lua.create_function(move |lua, (_, name, value): (Value, mlua::String, Value)| {
            let name = text(&name.as_bytes());
            if !matches!(name.as_str(), "PlacePosition" | "PortPosition") {
                // Остальные свойства наследуются от DummyObject.
                let f = super::method_inherited(lua, Handle::Entity(id), if set { "SetProperty" } else { "GetProperty" })?;
                return if set { f.call((Value::Nil, name, value)) } else { f.call((Value::Nil, name)) };
            }
            let s = shared(lua); let mut sh = s.borrow_mut(); ensure(&mut sh);
            let sub = sh.submarines.get_mut(&id).unwrap();
            let place = name == "PlacePosition";
            if set {
                let value = unwrap_param(value);
                let v = read_vector(&value).unwrap_or(Vec3::ZERO);
                if place { sub.place = v } else { sub.port = v }
                sh.world.src.entry(id).or_insert_with(|| xml::Element::new("Object")).set(&name, format!("{} {} {}", v.x, v.y, v.z));
                return Ok(Value::Nil)
            }
            let v = if place { sub.place } else { sub.port };
            drop(sh);
            let make: Function = lua.globals().get("__AIParam")?;
            make.call(vector(lua, v)?)
        }).map(Some);
    }
    if !matches!(key, "InitPosition" | "StartMotionToPort") { return Ok(None) }
    let reset = key == "InitPosition";
    lua.create_function(move |lua, _: Value| {
        let s = shared(lua); let mut sh = s.borrow_mut(); ensure(&mut sh);
        if reset { init(&mut sh, id) } else { start(&mut sh, id) }
        Ok(())
    }).map(Some)
}
