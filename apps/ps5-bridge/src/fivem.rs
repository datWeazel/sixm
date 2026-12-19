//! M15b76: FiveM resources on the PS5. The scripts run in sixm-script's FiveM runtime, as on PC; the game's functions here
//! answer at once from what the bridge knows anyway: us, the other players, the cars they sit in, our camera. A function
//! that would have to ask the game (street cars, rays, a free seat) is not there, so a script that checks for it can tell.
//! Shapes are FiveM's, as in mods/sixm/src/fivem.rs: degrees, 0 for nothing, a model's low 53 bits.

use std::collections::HashMap;

use larp_net::proto::{PlayerState, flags};
use mlua::{Table, Value};
use sixm_script::{Vm, fivem::Info};

use crate::scene::Shot;

const MODEL_BITS: u64 = (1 << 53) - 1;
/// How far a script's lists reach, as on PC.
const REACH: f32 = 424.0;
/// Numbers for entities: another player's ped, our own (a new one for each new body), a shared car, a car known by who is in it.
const PED: u32 = 0x1_0000;
const OWN: u32 = 0x10_0000;
const CAR: u32 = 0x100_0000;
const CAR_OF: u32 = 0x200_0000;

/// What the scripts' questions are answered from.
pub trait World {
    fn me(&self) -> Option<u32>;
    /// Ours too.
    fn state(&self, id: u32) -> Option<PlayerState>;
    fn ids(&self) -> Vec<u32>;
    /// Counts our bodies.
    fn body(&self) -> u32;
    /// Our health and the most it can be, from the game.
    fn health(&self) -> Option<(i32, i32)>;
    fn camera(&self) -> Option<Shot>;
}

#[derive(Clone, Copy)]
enum What { Ped, Car }
#[derive(Clone)]
struct Entity { what: What, id: u32, s: PlayerState }

fn number(v: &Value) -> Option<f64> {
    match v { Value::Integer(i) => Some(*i as f64), Value::Number(x) if x.is_finite() => Some(*x), _ => None }
}
fn riding(s: &PlayerState) -> bool { s.flags & flags::IN_VEHICLE != 0 && s.vehicle != 0 }
fn car_number(id: u32, s: &PlayerState) -> u32 {
    if !riding(s) { 0 } else if s.seat_parent != 0 { CAR + (s.seat_parent & 0xff_ffff) } else { CAR_OF + (id & 0xff_ffff) }
}
fn ped_number(w: &impl World, id: u32) -> u32 { if w.me() == Some(id) { OWN + (w.body() & 0xffff) } else { PED + (id & 0xffff) } }
type Three = (f32, f32, f32);
fn forward(s: &PlayerState) -> Three { let h = s.heading.to_radians(); (-h.sin(), h.cos(), 0.0) }

fn entity(w: &impl World, v: &Value) -> Option<Entity> {
    let n = number(v).filter(|n| n.fract() == 0.0 && (1.0..=f64::from(u32::MAX)).contains(n))? as u32;
    if n >= CAR {
        // whoever sits in it knows where it is; its driver best
        let mut inside: Vec<_> = w.ids().into_iter().filter_map(|id| Some((id, w.state(id)?))).filter(|(id, s)| car_number(*id, s) == n).collect();
        inside.sort_by_key(|(_, s)| s.seat);
        return inside.into_iter().next().map(|(id, s)| Entity { what: What::Car, id, s });
    }
    let id = if n >= OWN { w.me()? } else { w.ids().into_iter().find(|id| PED + (id & 0xffff) == n)? };
    (ped_number(w, id) == n).then(|| w.state(id)).flatten().map(|s| Entity { what: What::Ped, id, s })
}

/// Makes `vm` one FiveM scripts run in.
pub fn enable<W: World + Clone + 'static>(w: W, vm: &Vm, info: &Info) -> Result<(), String> {
    let t = vm.lua().create_table().map_err(|e| e.to_string())?;
    add(w, vm, &t).map_err(|e| e.to_string())?;
    vm.api("__fivem").raw_set("game", t).map_err(|e| e.to_string())?;
    vm.enable_fivem(info)
}

fn add<W: World + Clone + 'static>(world: W, vm: &Vm, t: &Table) -> mlua::Result<()> {
    let lua = vm.lua();
    macro_rules! give {
        ($name:literal, |$w:ident, $args:tt : $ty:ty| $body:expr) => {{
            let $w = world.clone();
            t.raw_set($name, lua.create_function(move |_, $args: $ty| Ok($body))?)?;
        }};
    }
    /// The ped or the car a script means, and nothing else.
    macro_rules! only { ($w:ident, $e:expr, $what:pat) => { entity(&$w, &$e).filter(|e| matches!(e.what, $what)) }; }
    give!("DoesEntityExist", |w, e: Value| entity(&w, &e).is_some());
    give!("IsEntityAPed", |w, e: Value| only!(w, e, What::Ped).is_some());
    give!("IsEntityAVehicle", |w, e: Value| only!(w, e, What::Car).is_some());
    give!("IsEntityAnObject", |_w, _e: Value| false);
    give!("GetEntityType", |w, e: Value| entity(&w, &e).map_or(0, |e| match e.what { What::Ped => 1, What::Car => 2 }));
    give!("GetEntityCoords", |w, (e, _): (Value, Value)| entity(&w, &e).map_or((0.0, 0.0, 0.0), |e| e.s.pos.into()));
    give!("GetEntityHeading", |w, e: Value| entity(&w, &e).map_or(0.0, |e| e.s.heading.rem_euclid(360.0)));
    give!("GetEntityRotation", |w, (e, _): (Value, Value)| entity(&w, &e).map_or((0.0, 0.0, 0.0), |e| (e.s.pitch, e.s.roll, e.s.heading)));
    give!("GetEntityPitch", |w, e: Value| entity(&w, &e).map_or(0.0, |e| e.s.pitch));
    give!("GetEntityRoll", |w, e: Value| entity(&w, &e).map_or(0.0, |e| e.s.roll));
    give!("GetEntitySpeed", |w, e: Value| entity(&w, &e).map_or(0.0, |e| e.s.velocity.iter().map(|v| v * v).sum::<f32>().sqrt()));
    give!("GetEntityVelocity", |w, e: Value| entity(&w, &e).map_or((0.0, 0.0, 0.0), |e| e.s.velocity.into()));
    give!("GetEntityForwardVector", |w, e: Value| entity(&w, &e).map_or((0.0, 0.0, 0.0), |e| forward(&e.s)));
    give!("GetOffsetFromEntityInWorldCoords", |w, (e, x, y, z): (Value, f32, f32, f32)| {
        let ok = [x, y, z].iter().all(|v| v.is_finite() && v.abs() < 100_000.0);
        entity(&w, &e).filter(|_| ok).map_or((0.0, 0.0, 0.0), |e| {
            let ([px, py, pz], (fx, fy, _)) = (e.s.pos, forward(&e.s));
            (px + fy * x + fx * y, py - fx * x + fy * y, pz + z)
        })
    });
    let health = |w: &W, e: Entity| match e.what {
        What::Ped if w.me() == Some(e.id) => w.health().map_or(i32::from(e.s.health), |h| h.0),
        What::Ped => i32::from(e.s.health),
        What::Car => 0,
    };
    give!("GetEntityHealth", |w, e: Value| entity(&w, &e).map_or(0, |e| health(&w, e)));
    // only ours is known; 0 for the rest, as for nothing
    for name in ["GetEntityMaxHealth", "GetPedMaxHealth"] {
        let w = world.clone();
        t.raw_set(name, lua.create_function(move |_, e: Value| Ok(only!(w, e, What::Ped).filter(|e| w.me() == Some(e.id)).and_then(|_| w.health()).map_or(0, |h| h.1)))?)?;
    }
    give!("IsEntityDead", |w, (e, _): (Value, Value)| only!(w, e, What::Ped).is_some_and(|e| e.s.flags & flags::DEAD != 0));
    give!("GetEntityModel", |w, e: Value| entity(&w, &e).map_or(0.0, |e| ((match e.what { What::Ped => e.s.model, What::Car => e.s.vehicle }) & MODEL_BITS) as f64));

    give!("PlayerPedId", |w, (): ()| w.me().filter(|me| w.state(*me).is_some()).map_or(0, |me| ped_number(&w, me)));
    give!("GetPlayerPed", |w, id: i64| {
        let id = if id < 0 { w.me() } else { u32::try_from(id).ok() };
        id.filter(|id| w.state(*id).is_some()).map_or(0, |id| ped_number(&w, id))
    });
    give!("IsPedAPlayer", |w, e: Value| only!(w, e, What::Ped).is_some());
    give!("NetworkGetPlayerIndexFromPed", |w, e: Value| only!(w, e, What::Ped).map_or(-1, |e| i64::from(e.id)));
    for name in ["NetworkGetNetworkIdFromEntity", "VehToNet"] {
        let w = world.clone();
        t.raw_set(name, lua.create_function(move |_, e: Value| Ok(only!(w, e, What::Car).map_or(0, |e| e.s.seat_parent)))?)?;
    }
    for name in ["NetworkGetEntityFromNetworkId", "NetToVeh"] {
        let w = world.clone();
        t.raw_set(name, lua.create_function(move |_, id: Value| {
            let n = number(&id).filter(|n| (1.0..16_777_216.0).contains(n)).map_or(0, |n| CAR + n as u32);
            Ok(if entity(&w, &Value::Integer(n.into())).is_some() { n } else { 0 })
        })?)?;
    }
    give!("IsPedInAnyVehicle", |w, (e, _): (Value, Value)| only!(w, e, What::Ped).is_some_and(|e| riding(&e.s)));
    for name in ["GetVehiclePedIsIn", "GetVehiclePedIsUsing"] {
        let w = world.clone();
        t.raw_set(name, lua.create_function(move |_, (e, _): (Value, Value)| Ok(only!(w, e, What::Ped).map_or(0, |e| car_number(e.id, &e.s))))?)?;
    }
    give!("GetPedInVehicleSeat", |w, (e, seat): (Value, i32)| only!(w, e, What::Car).map_or(0, |car| {
        let n = car_number(car.id, &car.s);
        w.ids().into_iter().find(|id| w.state(*id).is_some_and(|s| i32::from(s.seat) == seat && car_number(*id, &s) == n)).map_or(0, |id| ped_number(&w, id))
    }));
    let fuel: std::rc::Rc<std::cell::RefCell<HashMap<u32, f32>>> = Default::default();
    let kept = fuel.clone();
    give!("GetVehicleFuelLevel", |w, e: Value| only!(w, e, What::Car).map_or(0.0, |e| kept.borrow().get(&car_number(e.id, &e.s)).copied().unwrap_or(100.0)));
    give!("SetVehicleFuelLevel", |w, (e, level): (Value, f32)| if let (Some(e), true) = (only!(w, e, What::Car), level.is_finite()) {
        let mut f = fuel.borrow_mut();
        if f.len() >= 256 { f.clear(); }
        f.insert(car_number(e.id, &e.s), level.clamp(0.0, 100.0));
    });
    // as on PC: nobody knows how the game keeps a plate's letters
    give!("GetVehicleNumberPlateText", |_w, _e: Value| "");

    for name in ["GetGameplayCamCoord", "GetFinalRenderedCamCoord"] {
        let w = world.clone();
        t.raw_set(name, lua.create_function(move |_, _: Value| Ok(w.camera().map_or((0.0, 0.0, 0.0), |c| -> Three { c.at.into() })))?)?;
    }
    for name in ["GetGameplayCamRot", "GetFinalRenderedCamRot"] {
        let w = world.clone();
        t.raw_set(name, lua.create_function(move |_, _: Value| Ok(w.camera().map_or((0.0, 0.0, 0.0), |c| (c.pitch.to_degrees(), 0.0f32, c.heading.to_degrees()))))?)?;
    }
    for name in ["GetGameplayCamFov", "GetFinalRenderedCamFov"] {
        let w = world.clone();
        t.raw_set(name, lua.create_function(move |_, _: Value| Ok(w.camera().map_or(0.0, |c| c.fov)))?)?;
    }

    let near = |w: &W, cars: bool| -> Vec<u32> {
        let Some(here) = w.me().and_then(|m| w.state(m)).map(|s| s.pos) else { return Vec::new() };
        let mut out: Vec<u32> = w.ids().into_iter().filter_map(|id| Some((id, w.state(id)?)))
            .filter(|(_, s)| (0..3).map(|i| (s.pos[i] - here[i]).powi(2)).sum::<f32>().sqrt() <= REACH)
            .map(|(id, s)| if cars { car_number(id, &s) } else { ped_number(w, id) }).filter(|n| *n != 0).collect();
        out.sort_unstable();
        out.dedup();
        out
    };
    give!("_peds", |w, (): ()| near(&w, false));
    give!("_vehicles", |w, (): ()| near(&w, true));
    give!("_objects", |_w, (): ()| Vec::<u32>::new());
    // Marks on the map: none here yet, and not an error (PC answers 0 for what it can't make).
    give!("AddBlipForCoord", |_w, (_x, _y, _z): (Value, Value, Value)| 0);
    give!("AddBlipForRadius", |_w, (_x, _y, _z, _r): (Value, Value, Value, Value)| 0);
    give!("DoesBlipExist", |_w, _id: Value| false);
    for name in ["RemoveBlip", "SetBlipScale", "SetBlipSprite", "SetBlipColour", "SetBlipAlpha"] { t.raw_set(name, lua.create_function(|_, _: mlua::MultiValue| Ok(()))?)?; }
    Ok(())
}
