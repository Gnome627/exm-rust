//! Гнёзда частей машины в окнах кабины и кузова (`VehiclePartWnd`, `CBWnd::CreateChildVehiclePartWindow`,
//! `CabinWnd::SetupChildVehicleParts`, `BasketWnd::SetupChildVehicleParts`).
//!
//! Гнездо — окно размером с тип ресурса гнезда в клетках склада (`GetGeomSize` × клетка кузова):
//! у кабины — в точках `cabinFirstGunOrigin` (большое орудие) и `cabinSecondGunOrigin` раскладки, у
//! кузова — в месте орудия из прототипа кузова поверх сетки. Рисуется как `VehiclePartWnd::OnPaint`:
//! рамка `PaneGun` (при переносе подходящего предмета — зелёная, состояние «нажато»), подложка по
//! типу ресурса, клетка состояния (`GunCellSelected`, `GunCellSuitable`, `GunCellUnsuitable`),
//! сектор стрельбы (`GunAngle` на каждую сторону, куда орудие может повернуться) и иконка части.

use super::{Rect, Sprite, Ui};
use crate::game::Game;
use crate::world::World;
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::path::PathBuf;

/// Точки орудий кабины в раскладке HD (`UiLayout::cabinFirstGunOrigin`, `cabinSecondGunOrigin`).
const CABIN_FIRST_GUN: (f32, f32) = (736.0, 98.0);
const CABIN_SECOND_GUN: (f32, f32) = (370.0, 158.0);

/// Состояние гнезда (`SlotState`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Unselected,
    Selected,
    Suitable,
    Unsuitable,
    /// Своё место предмета, который из него взят (`SLOTSTATE_OWN_PLACE_IN_HIDDEN_MODE`).
    OwnPlace,
    /// Предмет несут где-то ещё, а сюда он встанет (`SLOTSTATE_SUITABLE_DISTANT`).
    SuitableDistant,
}

/// Гнездо на экране.
pub struct PartSlot {
    pub wnd: usize,
    pub vehicle: i32,
    pub slot: String,
    /// Часть в гнезде и её иконка; подложка — иконка типа ресурса гнезда.
    pub obj: Option<i32>,
    icon: Option<PathBuf>,
    bg: Option<PathBuf>,
    /// Стороны сектора стрельбы: 0 — слева, 1 — сверху, 2 — справа, 3 — снизу (`m3d::ui::Edges`).
    edges: Vec<u8>,
    pub state: State,
    /// Гнездо гаджета (`GadgetWnd`): место иконки в окне (окно — заготовка `wndGadget…Bg<NN>` со своим фоном).
    gadget: Option<Rect>,
}

pub struct Slots {
    pool: Vec<usize>,
    pub list: Vec<PartSlot>,
    /// Клетки состояний гнезда (`VehiclePartWnd`: `Cell`, `GunCellSelected`, `GunCellSuitable`,
    /// `GunCellUnsuitable`, `GunCellSuitable`) и стрелка сектора (`GunAngle`).
    cell_tex: [Option<PathBuf>; 5],
    angle_tex: Option<PathBuf>,
    /// Секторы по прототипу родителя и гнезду (модель родителя читается один раз).
    edges: HashMap<(String, String), Vec<u8>>,
    /// Окна гнёзд гаджетов окон кабины (`CabinWnd::CreateGadgetWnd`): окно кабины → тип ресурса → по порядку окно и
    /// место иконки.
    gadget_wnds: HashMap<usize, HashMap<&'static str, Vec<(usize, Rect)>>>,
}

/// Где на экране сетка кузова: окно кузова, место окна сетки в нём, сетка наибольшего размера,
/// поле кузова, клетка.
pub struct BasketGeom {
    pub wnd: usize,
    pub grid: Rect,
    pub max: (i32, i32),
    pub size: (i32, i32),
    pub cell: f32,
}

impl Slots {
    pub fn new(ui: &Ui) -> Self {
        let cell_tex = ["Cell", "GunCellSelected", "GunCellSuitable", "GunCellUnsuitable", "GunCellSuitable"].map(|n| ui.icon(n));
        Slots { pool: Vec::new(), list: Vec::new(), cell_tex, angle_tex: ui.icon("GunAngle"), edges: HashMap::new(), gadget_wnds: HashMap::new() }
    }

    /// Окна гаджетов окна кабины (`CreateGadgetWnd`, `GadgetWnd::CreateFromPattern`): фон `wndGadget<вид>Bg<NN>` —
    /// окно гнезда, `wndGadget<вид>Ico<NN>` — место иконки; обе заготовки снимаются, гнёзда ставит `layout`.
    pub fn register_gadgets(&mut self, ui: &mut Ui, cabin: usize) {
        for (kind, res) in [("Common", "GADGET_COMMON"), ("Weapon", "GADGET_WEAPON")] {
            let mut list = Vec::new();
            for n in 0..5 {
                let (Some(bg), ico) = (ui.find(cabin, &format!("wndGadget{kind}Bg{n:02}")), ui.find(cabin, &format!("wndGadget{kind}Ico{n:02}"))) else { continue };
                let b = ui.wnds[bg].bounds;
                let icon = ico.map_or(Rect::new(0.0, 0.0, b.w, b.h), |i| {
                    let r = ui.wnds[i].bounds;
                    Rect::new(r.x - b.x, r.y - b.y, r.w, r.h)
                });
                if let Some(i) = ico {
                    ui.detach(i);
                }
                ui.detach(bg);
                list.push((bg, icon));
            }
            self.gadget_wnds.entry(cabin).or_default().insert(res, list);
        }
    }

    /// Убрать гнёзда с экрана.
    pub fn clear(&mut self, ui: &mut Ui) {
        for &w in &self.pool {
            ui.detach(w);
        }
        for s in self.list.iter().filter(|s| s.gadget.is_some()) {
            ui.detach(s.wnd);
        }
        self.list.clear();
    }

    /// Разложить гнёзда машины (`SetupChildVehicleParts` кабины и кузова). Состояния — с прошлого
    /// раза, если гнездо осталось.
    pub fn layout(&mut self, ui: &mut Ui, game: &Game, world: &World, vehicles: &[(Option<i32>, Option<usize>, Option<BasketGeom>)]) {
        let old: HashMap<(i32, String), State> = self.list.iter().map(|s| ((s.vehicle, s.slot.clone()), s.state)).collect();
        self.clear(ui);
        let mut n = 0;
        for (vehicle, cabin, basket) in vehicles {
            let Some(v) = *vehicle else { continue };
            n = self.layout_one(ui, game, world, v, *cabin, basket.as_ref(), &old, n);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_one(&mut self, ui: &mut Ui, game: &Game, world: &World, v: i32, cabin: Option<usize>, basket: Option<&BasketGeom>, old: &HashMap<(i32, String), State>, mut n: usize) -> usize {
        let cell = basket.as_ref().map_or(45.0, |b| b.cell);
        let mut want: Vec<(usize, String, (f32, f32))> = Vec::new();
        if let Some(c) = cabin {
            for (s, first) in crate::garage::cabin_gun_slots(game, world, v) {
                want.push((c, s.id, if first { CABIN_FIRST_GUN } else { CABIN_SECOND_GUN }));
            }
        }
        if let Some(b) = basket {
            // `GetMaxRepositoryBounds`: левый верх сетки наибольшего размера (поле кузова — посередине).
            let x0 = b.grid.x - ((b.max.0 - b.size.0) / 2) as f32 * cell;
            let y0 = b.grid.y - ((b.max.1 - b.size.1) / 2) as f32 * cell;
            for (slot, (x, y)) in crate::garage::basket_gun_slots(world, v) {
                want.push((b.wnd, slot, (x as f32 * cell + x0, y as f32 * cell + y0)));
            }
        }
        // Гнёзда гаджетов (`CabinWnd::SetupGadgets`): номера групп кабины по порядку окон своего вида.
        if let Some(c) = cabin {
            for (res, first, last) in crate::gadgets::slots(world, v) {
                let Some(wnds) = self.gadget_wnds.get(&c).and_then(|m| m.iter().find(|(k, _)| k.eq_ignore_ascii_case(&res)).map(|(_, l)| l.clone())) else { continue };
                if first < 0 || last < first {
                    continue;
                }
                for (idx, id) in (first..=last).enumerate() {
                    let Some(&(wnd, icon_rect)) = wnds.get(idx) else { break };
                    ui.wnds[wnd].parent = Some(c);
                    ui.wnds[c].children.insert(0, wnd);
                    let slot = crate::gadgets::slot_name(id);
                    let obj = crate::gadgets::in_slot(world, v, id);
                    let icon = obj.and_then(|o| world.get(o)).and_then(|e| ui.icon(&e.prototype));
                    let state = old.get(&(v, slot.clone())).copied().unwrap_or(State::Unselected);
                    self.list.push(PartSlot { wnd, vehicle: v, slot, obj, icon, bg: None, edges: Vec::new(), state, gadget: Some(icon_rect) });
                }
            }
        }
        let proto = world.get(v).map_or(String::new(), |e| e.prototype.clone());
        let tree = crate::generator::slots(game, &proto);
        for (parent, slot, at) in want {
            let Some(desc) = tree.iter().find(|s| s.id.eq_ignore_ascii_case(&slot)) else { continue };
            let size = world.items.resource_size(&desc.resource);
            let bounds = Rect::new(at.0, at.1, size.0 as f32 * cell, size.1 as f32 * cell);
            let wnd = match self.pool.get(n) {
                Some(&w) => w,
                None => {
                    let mut w = ui.wnds[parent].clone();
                    w.name = String::new();
                    w.class = "VehiclePartWnd".into();
                    w.style = super::WS_IS_VISIBLE | super::WS_NOFRAME;
                    (w.pane, w.pane_flags, w.back, w.image, w.caption) = ("PaneGun".into(), 6, None, None, String::new());
                    w.children = Vec::new();
                    w.show_anim = None;
                    w.hide_anim = None;
                    w.progress = None;
                    let id = ui.add(w, parent);
                    ui.detach(id);
                    self.pool.push(id);
                    id
                }
            };
            ui.wnds[wnd].bounds = bounds;
            ui.wnds[wnd].parent = Some(parent);
            ui.wnds[parent].children.insert(0, wnd);
            let obj = world.part_in(v, &slot);
            let icon = obj.and_then(|o| world.get(o)).and_then(|e| ui.icon(&e.prototype));
            // Сектор — по точкам крепления гнезда на модели части-родителя.
            let parent_proto = desc.parent.and_then(|p| world.part_in(v, &tree[p].id)).and_then(|o| world.get(o)).map(|e| e.prototype.clone()).unwrap_or_default();
            let key = (parent_proto.to_ascii_lowercase(), slot.to_ascii_uppercase());
            let edges = match self.edges.get(&key) {
                Some(e) => e.clone(),
                None => {
                    let e = gun_edges(game, world, &parent_proto, &desc.resource, &desc.lps);
                    self.edges.insert(key, e.clone());
                    e
                }
            };
            let state = old.get(&(v, slot.clone())).copied().unwrap_or(State::Unselected);
            // #53: отдельная подложка спецоружия есть в ресурсах игры, но miscicons.xml
            // регистрирует для SPECIAL_WEAPON общую Invent_cell. Без файла остаётся иконка реестра.
            let special_bg = game.root.join("data/if/ico/InventoryDlg/specialweapon.dds");
            let bg = if world.items.resources.kind_of(&desc.resource, "SPECIAL_WEAPON") && special_bg.is_file() {
                Some(special_bg)
            } else {
                ui.icon(&desc.resource)
            };
            self.list.push(PartSlot { wnd, vehicle: v, bg, slot, obj, icon, edges, state, gadget: None });
            n += 1;
        }
        n
    }

    /// Гнездо под точкой экрана — только то, что получает мышь: панель вкладки поверх гнёзд закрывает их (issue #28).
    pub fn at(&self, ui: &Ui, x: f32, y: f32) -> Option<usize> {
        self.list.iter().position(|s| ui.wnds[s.wnd].parent.is_some() && ui.takes_mouse(s.wnd, x, y))
    }

    /// `VehiclePartWnd::OnPaint`. `hidden` — часть, которую несут из этого гнезда (её не видно).
    pub fn paint(&self, ui: &Ui, id: usize, original: &Rect, clipped: &Rect, hidden: Option<(i32, &str)>, out: &mut Vec<Sprite>) {
        let Some(s) = self.list.iter().find(|s| s.wnd == id) else { return };
        let w = &ui.wnds[id];
        let white = 0xFFFF_FFFF;
        // `GadgetWnd::OnPaint`: фон — у окна; клетка состояния и иконка — на месте иконки, рамка
        // `PaneSlotSuitableThin` вокруг него у подходящего.
        if let Some(r) = s.gadget {
            let cell = match s.state {
                State::Selected => Some(1),
                State::Suitable => Some(2),
                State::Unsuitable => Some(3),
                State::OwnPlace => Some(4),
                _ => None,
            };
            if let Some(c) = cell {
                ui.imaged(original, clipped, &r, white, self.cell_tex[c].clone(), [0.0, 0.0, 1.0, 1.0], out);
            }
            let hidden_here = hidden.is_some_and(|(v, slot)| v == s.vehicle && slot == s.slot);
            if s.obj.is_some() && !hidden_here {
                ui.imaged(original, clipped, &r, white, s.icon.clone(), [0.0, 0.0, 1.0, 1.0], out);
            }
            if matches!(s.state, State::Suitable | State::SuitableDistant | State::OwnPlace) {
                let bar = ui.pane_bar_used("PaneSlotSuitableThin", 0);
                let frame = Rect::new(original.x + r.x - bar, original.y + r.y - bar, r.w + bar * 2.0, r.h + bar * 2.0);
                ui.paint_pane_state("PaneSlotSuitableThin", 6, 0, &Rect::new(0.0, 0.0, frame.w, frame.h), white, &frame, &frame, out);
            }
            return;
        }
        let full = Rect::new(0.0, 0.0, w.bounds.w, w.bounds.h);
        // `DrawFrame`: рамка шире окна на заходящую полосу; к подходящему — «нажатая».
        let down = matches!(s.state, State::Suitable | State::OwnPlace | State::SuitableDistant);
        let state = if down { 1 } else { 0 };
        let bar = ui.pane_bar_used("PaneGun", state);
        let grown = Rect::new(original.x - bar, original.y - bar, original.w + bar * 2.0, original.h + bar * 2.0);
        let grown_clip = Rect::new(clipped.x - bar, clipped.y - bar, clipped.w + bar * 2.0, clipped.h + bar * 2.0);
        ui.paint_pane_state("PaneGun", w.pane_flags, state, &Rect::new(0.0, 0.0, grown.w, grown.h), white, &grown, &grown_clip, out);
        // `DrawBg`: подложка по типу ресурса.
        ui.imaged(original, clipped, &full, white, s.bg.clone(), [0.0, 0.0, 1.0, 1.0], out);
        // `DrawSelection`: клетка состояния (у «далёкого подходящего» её нет).
        let cell = match s.state {
            State::Selected => Some(1),
            State::Suitable => Some(2),
            State::Unsuitable => Some(3),
            State::OwnPlace => Some(4),
            _ => None,
        };
        if let Some(c) = cell {
            ui.imaged(original, clipped, &full, white, self.cell_tex[c].clone(), [0.0, 0.0, 1.0, 1.0], out);
        }
        // `DrawGunAngleEdges`: стрелка на каждую сторону сектора, повёрнутая вокруг середины окна.
        for &e in &s.edges {
            let (hw, hh) = match e {
                0 | 2 => (original.h * 0.5, original.w * 0.25),
                _ => (original.w * 0.5, original.h * 0.25),
            };
            let angle = [-FRAC_PI_2, 0.0, FRAC_PI_2, PI][e as usize];
            let (cx, cy) = (original.x + original.w * 0.5, original.y + original.h * 0.5);
            out.push(super::hud::rotated_about(self.angle_tex.clone(), (cx, cy - hh), (hw, hh), white, angle, (0.0, hh)));
        }
        if hidden.is_some_and(|(v, slot)| v == s.vehicle && slot == s.slot) {
            return;
        }
        if s.obj.is_some() {
            ui.imaged(original, clipped, &full, white, s.icon.clone(), [0.0, 0.0, 1.0, 1.0], out);
        }
    }
}

/// Стороны сектора стрельбы гнезда (`VehiclePartWnd::GetGunAngleEdges`): по пределам поворота точек
/// крепления гнезда у модели части-родителя (`GetGunHorizontalStopAngles`: только у гнёзд орудий,
/// иначе 0 и 0), каждая — в четверть круга со сдвигом на 45°; сектор шире круга — все четыре; в
/// конце левая и правая меняются местами (окно смотрит на машину сверху).
fn gun_edges(game: &Game, world: &World, parent_proto: &str, resource: &str, lps: &[String]) -> Vec<u8> {
    let model = game.prototype_model(parent_proto).and_then(|m| game.model_file(m)).and_then(|f| crate::formats::gam::Model::load(&f).ok());
    let gun = world.items.resources.kind_of(resource, "GUN");
    let quadrant = |a: f32| (((a + 2.356_194_5) * 0.636_619_75) as i32).rem_euclid(4) as u8;
    let to_2pi = |a: f32| a.rem_euclid(TAU);
    let to_pi = |a: f32| (a + PI).rem_euclid(TAU) - PI;
    let mut edges: Vec<u8> = Vec::new();
    let mut add = |e: u8, edges: &mut Vec<u8>| {
        if !edges.contains(&e) {
            edges.push(e);
        }
    };
    for lp in lps {
        let (left, right) = match (&model, gun) {
            (Some(m), true) => {
                let (min, max) = m.load_point_limits(lp);
                (-max[1], -min[1])
            }
            _ => (0.0, 0.0),
        };
        if right - left > TAU {
            return vec![0, 1, 2, 3];
        }
        let (l, r) = (quadrant(to_2pi(left)), quadrant(to_2pi(right)));
        if l == r {
            if to_pi(left) > to_pi(right) {
                for e in 0..4 {
                    add(e, &mut edges);
                }
            } else {
                add(l, &mut edges);
            }
        } else {
            let mut e = l;
            loop {
                add(e, &mut edges);
                if e == r {
                    break;
                }
                e = (e + 1) & 3;
            }
        }
    }
    let mut out: Vec<u8> = edges.into_iter().map(|e| match e {
        0 => 2,
        2 => 0,
        e => e,
    }).collect();
    out.sort_unstable();
    out
}
