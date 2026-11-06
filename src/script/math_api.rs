//! Вектор и кватернион Lua — userdata, как luavector.cpp / luaquaternion.cpp оригинала.
use super::*;
use mlua::UserDataFields;

#[derive(Clone, Copy)]
pub(crate) struct Vector(pub Vec3);
#[derive(Clone, Copy)]
pub(crate) struct Quaternion(pub Quat);
#[derive(Clone)]
pub(crate) struct AIParam(pub Value);

impl UserData for AIParam {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_function(MetaMethod::Index, |lua, (this,key): (AnyUserData,Value)| {
            let value = this.borrow::<AIParam>()?.0.clone();
            let proxy = lua.create_table()?; proxy.raw_set(1,value)?;
            let meta: Table = lua.globals().get("__AIParamMeta")?;
            let f: Function = meta.get("__index")?; f.call::<Value>((proxy,key))
        });
        m.add_meta_function(MetaMethod::NewIndex, |lua, (this,key,value): (AnyUserData,Value,Value)| {
            let previous = this.borrow::<AIParam>()?.0.clone();
            let proxy = lua.create_table()?; proxy.raw_set(1,previous)?;
            let meta: Table = lua.globals().get("__AIParamMeta")?;
            let f: Function = meta.get("__newindex")?; f.call::<()>((proxy.clone(),key,value))?;
            this.borrow_mut::<AIParam>()?.0 = copy_param(lua, proxy.raw_get(1)?)?;
            Ok(())
        });
        for (method,key) in [(MetaMethod::Eq,"__eq"),(MetaMethod::Lt,"__lt"),(MetaMethod::Le,"__le")] {
            m.add_meta_function(method, move |lua, (a,b): (Value,Value)| {
                let meta: Table = lua.globals().get("__AIParamMeta")?;
                let f: Function = meta.get(key)?; f.call::<bool>((a,b))
            });
        }
    }
}

fn copy_param(lua: &Lua, value: Value) -> mlua::Result<Value> {
    if let Value::UserData(u) = &value {
        if let Ok(v) = u.borrow::<Vector>() { return lua.create_userdata(*v).map(Value::UserData) }
        if let Ok(q) = u.borrow::<Quaternion>() { return lua.create_userdata(*q).map(Value::UserData) }
        if let Ok(p) = u.borrow::<AIParam>() { return copy_param(lua, p.0.clone()) }
    }
    if let Value::Table(t) = &value {
        let out = lua.create_table()?;
        for pair in t.pairs::<Value,Value>() { let (k,v) = pair?; out.raw_set(k,v)?; }
        return Ok(Value::Table(out))
    }
    Ok(value)
}

fn unknown(key: &str) -> Value { if key.len() == 1 { Value::Nil } else { Value::Integer(0) } }

impl UserData for Vector {
    fn add_fields<F: UserDataFields<Self>>(f: &mut F) {
        f.add_field_method_get("x", |_, v| Ok(v.0.x)); f.add_field_method_set("x", |_, v, x: f32| { v.0.x=x; Ok(()) });
        f.add_field_method_get("y", |_, v| Ok(v.0.y)); f.add_field_method_set("y", |_, v, y: f32| { v.0.y=y; Ok(()) });
        f.add_field_method_get("z", |_, v| Ok(v.0.z)); f.add_field_method_set("z", |_, v, z: f32| { v.0.z=z; Ok(()) });
        f.add_field_method_get("internalTag", |_, _| Ok(1001));
    }
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("lengthSq", |_, v, ()| { let v=v.0.as_dvec3(); Ok(v.length_squared()) });
        m.add_method("length", |_, v, ()| Ok(v.0.as_dvec3().length()));
        m.add_method("normalize", |_, v, ()| {
            // Lua возвращает НОВЫЙ вектор, с FLT_EPSILON под корнем (не CVector::normalize).
            let inv = (1.0 / (v.0.as_dvec3().length_squared() + f32::EPSILON as f64).sqrt()) as f32;
            Ok(Vector(v.0 * inv))
        });
        m.add_method("dot", |_, v, b: AnyUserData| Ok(v.0.as_dvec3().dot(b.borrow::<Vector>()?.0.as_dvec3())));
        m.add_method("cross", |_, v, b: AnyUserData| Ok(Vector(v.0.cross(b.borrow::<Vector>()?.0))));
        for (name, value) in [("zero", Vec3::ZERO), ("one", Vec3::ONE)] {
            m.add_function(name, move |_, args: Variadic<Value>| {
                let Some(Value::UserData(u)) = args.first() else { return Err(mlua::Error::runtime("CVector expected")) };
                u.borrow_mut::<Vector>()?.0 = value;
                Ok(args.last().cloned().unwrap_or(Value::Nil))
            });
        }
        m.add_meta_method(MetaMethod::Index, |_, _, key: String| Ok(unknown(&key)));
        m.add_meta_method(MetaMethod::NewIndex, |_, _, _: (Value, Value)| Ok(()));
        m.add_meta_method(MetaMethod::Add, |_, a, b: AnyUserData| Ok(Vector(a.0 + b.borrow::<Vector>()?.0)));
        m.add_meta_method(MetaMethod::Sub, |_, a, b: AnyUserData| Ok(Vector(a.0 - b.borrow::<Vector>()?.0)));
        m.add_meta_method(MetaMethod::Unm, |_, a, ()| Ok(Vector(-a.0)));
        m.add_meta_function(MetaMethod::Mul, |_, (a,b): (Value, Value)| {
            let (v, scale) = match (a,b) {
                (Value::UserData(v), Value::Number(s)) | (Value::Number(s), Value::UserData(v)) => (v, s as f32),
                (Value::UserData(v), Value::Integer(s)) | (Value::Integer(s), Value::UserData(v)) => (v, s as f32),
                _ => return Err(mlua::Error::runtime("CVector: bad multiplier")),
            };
            let value = v.borrow::<Vector>()?.0; Ok(Vector(value * scale))
        });
        m.add_meta_method(MetaMethod::Call, |_, _, _: Variadic<Value>| Ok(0));
        m.add_meta_method(MetaMethod::ToString, |_, v, ()| Ok(format!("({:.3}, {:.3}, {:.3})", v.0.x, v.0.y, v.0.z)));
    }
}

impl UserData for Quaternion {
    fn add_fields<F: UserDataFields<Self>>(f: &mut F) {
        f.add_field_method_get("x", |_, q| Ok(q.0.x)); f.add_field_method_set("x", |_, q, x: f32| { q.0.x=x; Ok(()) });
        f.add_field_method_get("y", |_, q| Ok(q.0.y)); f.add_field_method_set("y", |_, q, y: f32| { q.0.y=y; Ok(()) });
        f.add_field_method_get("z", |_, q| Ok(q.0.z)); f.add_field_method_set("z", |_, q, z: f32| { q.0.z=z; Ok(()) });
        f.add_field_method_get("w", |_, q| Ok(q.0.w)); f.add_field_method_set("w", |_, q, w: f32| { q.0.w=w; Ok(()) });
        f.add_field_method_get("internalTag", |_, _| Ok(1003));
    }
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("Norm", |_, q, ()| Ok(q.0.length()));
        m.add_method("getConjugated", |_, q, ()| Ok(Quaternion(q.0.conjugate())));
        m.add_method("getInversed", |_, q, ()| Ok(Quaternion(if q.0.length_squared() > 0.0 { q.0.conjugate().normalize() } else { Quat::IDENTITY })));
        for (name, op) in [("Identity",0), ("Zero",1), ("Normalize",2), ("RotX",3), ("RotY",4), ("RotZ",5), ("FromAxisAngle",6), ("fromYPR",7)] {
            m.add_function(name, move |_, args: Variadic<Value>| {
                let Some(Value::UserData(u)) = args.first() else { return Err(mlua::Error::runtime("Quaternion expected")) };
                let n = |i: usize| args.get(i).map(num).unwrap_or(0.0);
                let mut q = u.borrow_mut::<Quaternion>()?;
                q.0 = match op {
                    0 => Quat::IDENTITY, 1 => Quat::from_xyzw(0.0,0.0,0.0,0.0),
                    2 => if q.0.length_squared() > 0.0 { q.0.normalize() } else { Quat::IDENTITY },
                    3 => Quat::from_rotation_x(n(1)), 4 => Quat::from_rotation_y(n(1)), 5 => Quat::from_rotation_z(n(1)),
                    6 => { let axis = args.get(1).and_then(read_vector).ok_or_else(|| mlua::Error::runtime("CVector expected"))?;
                        let (s,c) = (n(2) * 0.5).sin_cos(); Quat::from_xyzw(axis.x*s, axis.y*s, axis.z*s, c) },
                    _ => { let mat = glam::Mat3::from_rotation_z(n(3)) * glam::Mat3::from_rotation_x(n(2)) * glam::Mat3::from_rotation_y(n(1)); Quat::from_mat3(&mat) },
                };
                drop(q);
                // Функции оригинала ничего не кладут в стек: возвращается последний аргумент, не всегда self.
                Ok(args.last().cloned().unwrap_or(Value::Nil))
            });
        }
        m.add_meta_method(MetaMethod::Index, |_, _, key: String| Ok(unknown(&key)));
        m.add_meta_method(MetaMethod::NewIndex, |_, _, _: (Value, Value)| Ok(()));
        m.add_meta_function(MetaMethod::Mul, |_, (a,b): (Value, Value)| {
            match (&a, &b) {
                (Value::UserData(a), Value::UserData(b)) => Ok(Quaternion(a.borrow::<Quaternion>()?.0 * b.borrow::<Quaternion>()?.0)),
                (Value::UserData(q), Value::Number(_) | Value::Integer(_)) => Ok(Quaternion(q.borrow::<Quaternion>()?.0 * num(&b))),
                (Value::Number(_) | Value::Integer(_), Value::UserData(q)) => Ok(Quaternion(q.borrow::<Quaternion>()?.0 * num(&a))),
                _ => Err(mlua::Error::runtime("Quaternion: bad multiplier")),
            }
        });
        m.add_meta_method(MetaMethod::Call, |_, _, _: Variadic<Value>| Ok(0));
        m.add_meta_method(MetaMethod::ToString, |_, q, ()| Ok(format!("({:.3}, {:.3}, {:.3}, {:.3})",q.0.x,q.0.y,q.0.z,q.0.w)));
    }
}

pub(super) fn install(lua: &Lua, g: &Table) -> mlua::Result<()> {
    for (name, quat) in [("CVector", false), ("Quaternion", true)] {
        g.set(name, lua.create_function(move |lua, args: Variadic<Value>| {
            if args.len() == 1 {
                if let Value::UserData(u) = &args[0] {
                    if quat { if let Ok(q) = u.borrow::<Quaternion>() { return lua.create_userdata(*q).map(Value::UserData) } }
                    else if let Ok(v) = u.borrow::<Vector>() { return lua.create_userdata(*v).map(Value::UserData) }
                    return Ok(args[0].clone())
                }
            }
            let mut v = [0.0;4];
            for (i, item) in args.iter().take(if quat {4} else {3}).enumerate() {
                v[i] = match item { Value::Nil => 0.0, Value::Integer(n) => *n as f32, Value::Number(n) => *n as f32,
                    Value::String(s) => s.to_str()?.parse().map_err(mlua::Error::external)?, _ => return Err(mlua::Error::runtime("number expected")) };
            }
            if quat { lua.create_userdata(Quaternion(Quat::from_array(v))).map(Value::UserData) }
            else { lua.create_userdata(Vector(Vec3::new(v[0],v[1],v[2]))).map(Value::UserData) }
        })?)?;
    }
    let ai_vector = |v: Value| {
        read_vector(&v).unwrap_or_else(|| match v {
            Value::Integer(n) => Vec3::new(n as f32,0.0,0.0), Value::Number(n) => Vec3::new(n as f32,0.0,0.0),
            Value::String(s) => {
                let s = text(&s.as_bytes());
                let values: Vec<f32> = s.split(|c: char| c.is_whitespace() || ",;()[]".contains(c)).filter_map(|v| v.parse().ok()).collect();
                Vec3::new(values.first().copied().unwrap_or(0.0),values.get(1).copied().unwrap_or(0.0),values.get(2).copied().unwrap_or(0.0))
            }
            _ => Vec3::ZERO,
        })
    };
    g.set("__AIVector", lua.create_function(move |_, v: Value| Ok(Vector(ai_vector(v))))?)?;
    let ranges = Rc::new(RefCell::new(Vec::<Box<Vec3>>::new()));
    g.set("__AIRange", lua.create_function(move |_, v: Value| {
        let v = ai_vector(v); let mut range = Box::new(Vec3::new(v.x,v.z,0.0));
        let pointer = range.as_mut() as *mut Vec3 as *mut std::ffi::c_void;
        ranges.borrow_mut().push(range);
        Ok(mlua::LightUserData(pointer))
    })?)?;
    g.set("__AINumber", lua.create_function(|_, (v, integer): (AnyUserData, bool)| {
        let x = if let Ok(v) = v.borrow::<Vector>() { v.0.x } else if let Ok(q) = v.borrow::<Quaternion>() { q.0.x } else {0.0};
        Ok(if integer { Value::Integer(x.to_bits() as i32 as i64) } else { Value::Number(x as f64) })
    })?)?;
    g.set("__AIValue", lua.create_function(|_, v: Value| Ok(super::unwrap_param(v)))?)?;
    g.set("__AICopy", lua.create_function(|lua, v: Value| copy_param(lua,v))?)?;
    g.set("__AICreate", lua.create_function(|lua, v: Value| Ok(AIParam(copy_param(lua,v)?)))?)?;
    lua.load(include_str!("aiparam.lua")).set_name("AIParam").exec()?;
    Ok(())
}
