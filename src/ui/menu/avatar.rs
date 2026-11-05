//! Аватар игрока сетевой игры (`MULTYPLAYER-TODO.md`, «Аватар»): модель человека, скин и облик (конфигурация мешей,
//! `gam::Model::visible_cfg`). Окно выбора (`Top::Avatar`) открывается кнопкой из окна «Новая игра» и строится кодом из
//! образцов окна сложности (затемнение, рамка, заголовок, список, кнопки) и портрета титров (`wndPortrait`); портреты
//! игроков в меню паузы — `avatar_portrait`. Модели, которой нет (у хоста нет мода гостя), окно модели не рисует —
//! `set_model_look` отвечает `false`, вылета нет.

use super::super::model::ModelWnd;
use super::*;

/// Аватар: модель из `animmodels.xml`, скин и облик. По сети и в профиле — строкой `модель:скин:облик`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Avatar {
    pub model: String,
    pub skin: usize,
    pub cfg: usize,
}

impl Avatar {
    pub fn parse(s: &str) -> Option<Avatar> {
        let mut it = s.trim().split(':');
        let model = it.next()?.trim().to_ascii_lowercase();
        if model.is_empty() {
            return None;
        }
        let mut num = || it.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        let skin = num();
        Some(Avatar { model, skin, cfg: num() })
    }

    pub fn text(&self) -> String {
        format!("{}:{}:{}", self.model, self.skin, self.cfg)
    }
}

/// Модели людей для аватара — из `animmodels.xml`: жители (`r1_man`, `r2_woman`…) и маски героев (`mask_*`); люди из
/// модов попадают сюда сами. Жители — первыми.
pub fn models(game: &Game) -> Vec<String> {
    let human = |id: &str| {
        let b = id.as_bytes();
        id.starts_with("mask_") || (b.len() > 3 && b[0] == b'r' && b[1].is_ascii_digit() && b[2] == b'_' && (id.ends_with("_man") || id.ends_with("_woman")))
    };
    let mut list: Vec<String> = game.model_files().into_iter().map(|(id, _)| id).filter(|id| human(id)).collect();
    list.sort();
    list.dedup();
    list.sort_by_key(|id| id.starts_with("mask_"));
    list
}

/// Подпись модели в списке: «Мужчина (r1)», «Женщина (r2)», «Маска: lisa».
pub fn title(model: &str) -> String {
    if let Some(m) = model.strip_prefix("mask_") {
        return trf("avatar.mask", &[("m", &m)]);
    }
    match model.split_once('_') {
        Some((region, "man")) => trf("avatar.man", &[("region", &region)]),
        Some((region, "woman")) => trf("avatar.woman", &[("region", &region)]),
        _ => model.to_string(),
    }
}

/// Скинов и обликов у модели (нет модели — по одному).
pub fn counts(model: &str) -> (usize, usize) {
    super::super::model::load(model).map_or((1, 1), |m| (m.skins.len().max(1), m.cfg_count()))
}

/// Случайный аватар («Случайно» и первый вход без выбора).
pub fn random(models: &[String], rand: &mut crate::combat::Rand) -> Avatar {
    let Some(model) = models.get(rand.next() as usize % models.len().max(1)).cloned() else { return Avatar::default() };
    let (skins, cfgs) = counts(&model);
    Avatar { skin: rand.next() as usize % skins, cfg: rand.next() as usize % cfgs, model }
}

/// Окно выбора аватара.
pub(super) struct AvatarWnd {
    pub wnd: usize,
    view: Option<ModelWnd>,
    model_cb: Option<usize>,
    /// Облик — номер вводится руками (обликов у модели бывают тысячи), рядом — «из N».
    cfg_edit: Option<usize>,
    cfg_lbl: Option<usize>,
    skin_lbl: Option<usize>,
    pub models: Vec<String>,
    cur: Avatar,
    pub rand: crate::combat::Rand,
}

impl Menu {
    /// Окно выбора аватара: копия окна сложности без детей (затемнение во весь экран), в рамке — заголовок, модель во
    /// вьюпорте (кадр портрета титров, анфас — решение пользователя 26.10.2026), строки «Модель» (список), «Облик»
    /// (поле номера и «из скольких»), «Скин» (◄ номер из скольких ►), внизу «Случайно» и «Готово».
    pub(super) fn build_avatar(&mut self, game: &Game) {
        let Some((d, cb)) = self.difficulty else { return };
        let find = |m: &Menu, n: &str| m.ui.find(d, n);
        let (Some(frame), Some(btn), Some(title_pat)) = (find(self, "wndMainFrame"), find(self, "btnChose"), find(self, "lbl")) else { return };
        let sep = self.new_game.as_ref().and_then(|f| f.separator).or_else(|| find(self, "wndSeparator1"));
        let emboss = find(self, "emboss_btnChose");
        let label = self.new_game.as_ref().and_then(|f| f.labels.first().map(|l| l.0));
        let portrait = self.credits.as_ref().and_then(|c| c.portrait.as_ref()).map(|p| p.wnd);
        let mut root = self.ui.wnds[d].clone();
        (root.children, root.parent, root.name) = (Vec::new(), None, "wndAvatar".into());
        let w = self.ui.wnds.len();
        self.ui.wnds.push(root);
        // Своё окно (у оригинала нет): числа — в единицах HD CR, в интерфейсе оригинала ужаты (#96).
        let sc = |v: f32| v * crate::ui::layout::own_scale();
        #[allow(non_snake_case)]
        let W: f32 = sc(680.0);
        #[allow(non_snake_case)]
        let H: f32 = sc(752.0);
        #[allow(non_snake_case)]
        let FIELD_W: f32 = sc(334.0);
        let f = self.ui.wnds[frame].bounds;
        let (cx, cy) = (f.x + f.w * 0.5, f.y + f.h * 0.5);
        let (x0, y0) = ((cx - W * 0.5).round(), (cy - H * 0.5).round());
        let (left, inner) = (x0 + sc(50.0), W - sc(100.0));
        let field_x = left + inner - FIELD_W;
        let copy = |m: &mut Menu, pattern: usize, name: &str, caption: &str, r: Rect| -> usize {
            let mut c = m.ui.wnds[pattern].clone();
            (c.children, c.name, c.caption, c.bounds) = (Vec::new(), name.into(), caption.into(), r);
            let id = m.ui.add(c, w);
            m.register(game, id);
            id
        };
        copy(self, title_pat, "", tr("avatar.title"), Rect::new(left, y0 + sc(32.0), inner, sc(70.0)));
        let view = portrait.map(|p| {
            let id = copy(self, p, "wndAvatarView", "", Rect::new(cx - sc(170.0), y0 + sc(112.0), sc(340.0), sc(320.0)));
            // Поясной кадр образца, как портреты в баре: анфас, не вращается. Модель вдвое дальше и вдвое крупнее —
            // кадр тот же, а ближняя плоскость отсечения относительно вдвое ближе: у масок с длинным носом он не
            // срезается.
            let mut v = ModelWnd::npc(&self.ui, id);
            v.default_translation *= 2.0;
            v.scale *= 2.0;
            v
        });
        let rows = [y0 + sc(446.0), y0 + sc(504.0), y0 + sc(562.0)];
        let lbl = |m: &mut Menu, text: &str, r: Rect, format: i32| label.map(|l| {
            let id = copy(m, l, "", text, r);
            m.ui.wnds[id].format = format;
            id
        });
        lbl(self, tr("avatar.model"), Rect::new(left, rows[0], field_x - left - sc(16.0), sc(36.0)), text::TF_RIGHT);
        let model_cb = Some(copy(self, cb, "cbAvatarModel", "", Rect::new(field_x, rows[0], FIELD_W, sc(51.0))));
        // Облик: поле номера (образец — поле имени нового профиля) и «из N».
        lbl(self, tr("avatar.look"), Rect::new(left, rows[1], field_x - left - sc(16.0), sc(51.0)), text::TF_RIGHT);
        let cfg_edit = self.new_profile_wnd.and_then(|w| self.ui.find(w, "editName")).map(|e| {
            let mut c = self.ui.wnds[e].clone();
            (c.children, c.name, c.caption, c.bounds) = (Vec::new(), "editAvatarCfg".into(), String::new(), Rect::new(field_x, rows[1], sc(120.0), sc(51.0)));
            c.style &= !super::WS_EDIT_QUICK_ERASE;
            let id = self.ui.add(c, w);
            self.register(game, id);
            id
        });
        let cfg_lbl = lbl(self, "", Rect::new(field_x + sc(136.0), rows[1], FIELD_W - sc(136.0), sc(51.0)), text::TF_LEFT);
        // Скин: ◄ номер из скольких ► (скинов мало).
        let y = rows[2];
        lbl(self, tr("avatar.skin"), Rect::new(left, y, field_x - left - sc(16.0), sc(51.0)), text::TF_RIGHT);
        for (name, caption, x) in [("btnSkinPrev", "<", field_x), ("btnSkinNext", ">", field_x + FIELD_W - sc(60.0))] {
            let b = copy(self, btn, name, "", Rect::new(x, y + sc(3.0), sc(60.0), sc(45.0)));
            if let Some(wd) = self.widgets.get_mut(&b) {
                wd.caption = caption.into();
            }
        }
        let skin_lbl = lbl(self, "", Rect::new(field_x + sc(60.0), y, FIELD_W - sc(120.0), sc(51.0)), text::TF_CENTER);
        if let Some(s) = sep {
            copy(self, s, "", "", Rect::new(left, y0 + sc(641.0), inner, sc(3.0)));
            copy(self, s, "", "", Rect::new(left, y0 + sc(102.0), inner, sc(3.0)));
        }
        let (bw, by) = (self.ui.wnds[btn].bounds.w, y0 + sc(656.0));
        for (name, caption, x) in [("btnAvatarRandom", tr("avatar.random"), cx - sc(10.0) - bw), ("btnAvatarOk", tr("avatar.done"), cx + sc(10.0))] {
            let b = copy(self, btn, name, "", Rect::new(x, by, bw, sc(45.0)));
            self.ui.wnds[b].tip.clear();
            if let Some(wd) = self.widgets.get_mut(&b) {
                wd.caption = caption.into();
            }
            if let Some(e) = emboss {
                copy(self, e, "", "", Rect::new(x - sc(2.0), by - sc(3.0), bw + sc(5.0), sc(51.0)));
            }
        }
        // Рамка — последней: последний ребёнок рисуется ниже всех.
        copy(self, frame, "", "", Rect::new(x0, y0, W, H));
        self.avatar = Some(AvatarWnd { wnd: w, view, model_cb, cfg_edit, cfg_lbl, skin_lbl, models: models(game), cur: Avatar::default(), rand: crate::combat::Rand::new(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.subsec_nanos())) });
    }

    /// Аватар профиля (`Settings::coop_avatar`), а нет или модели такой нет — случайный (и он запоминается).
    pub(super) fn profile_avatar(&mut self) -> Avatar {
        let models = self.avatar.as_ref().map(|a| a.models.clone()).unwrap_or_default();
        if let Some(a) = Avatar::parse(&self.settings.coop_avatar).filter(|a| models.contains(&a.model)) {
            return a;
        }
        let Some(aw) = self.avatar.as_mut() else { return Avatar::default() };
        let a = random(&models, &mut aw.rand);
        self.settings.coop_avatar = a.text();
        a
    }

    /// Окно показано: аватар профиля. Окно «Новая игра» под ним снимается с экрана (фон панелей полупрозрачный, его
    /// подписи просвечивали) и возвращается в `avatar_done` таким, каким было, — без перезаполнения полей.
    pub(super) fn avatar_fill(&mut self) {
        if let Some((d, _)) = self.difficulty {
            self.ui.detach(d);
        }
        let cur = self.profile_avatar();
        let Some(aw) = self.avatar.as_mut() else { return };
        aw.cur = cur;
        self.avatar_apply();
    }

    /// Аватар — в окно: облик и скин в пределах модели, список, подписи «N из M», модель с случайной стоячей анимацией.
    fn avatar_apply(&mut self) {
        let Some(aw) = self.avatar.as_mut() else { return };
        let (skins, cfgs) = counts(&aw.cur.model);
        aw.cur.skin %= skins;
        aw.cur.cfg %= cfgs;
        let a = aw.cur.clone();
        let names: Vec<String> = aw.models.iter().map(|m| title(m)).collect();
        let sel = aw.models.iter().position(|m| *m == a.model).unwrap_or(0);
        let (cb, cfg_edit, cfg_lbl, skin_lbl) = (aw.model_cb, aw.cfg_edit, aw.cfg_lbl, aw.skin_lbl);
        if let Some(v) = aw.view.as_mut() {
            if !v.npc_setup(&a.model, a.skin, a.cfg, &mut aw.rand) {
                v.clear(&mut self.ui);
            }
        }
        self.set_combo(cb, names, sel);
        if let Some(l) = skin_lbl {
            self.ui.wnds[l].caption = trf("avatar.of", &[("n", &(a.skin + 1)), ("total", &skins)]);
        }
        if let Some(l) = cfg_lbl {
            self.ui.wnds[l].caption = trf("avatar.of_total", &[("total", &cfgs)]);
        }
        // Поле облика — номером, если в нём не он же (набираемое руками не трогается).
        if self.edit_text(cfg_edit).trim().parse::<usize>().ok() != Some(a.cfg + 1) {
            self.set_edit(cfg_edit, (a.cfg + 1).to_string());
        }
    }

    /// Номер облика, набранный в поле: годный (1…N) и другой — облик сменился.
    fn avatar_typed(&mut self) {
        let Some(aw) = self.avatar.as_ref() else { return };
        let (_, cfgs) = counts(&aw.cur.model);
        let Some(n) = self.edit_text(aw.cfg_edit).trim().parse::<usize>().ok().filter(|&n| n >= 1 && n <= cfgs) else { return };
        if n - 1 != aw.cur.cfg {
            self.avatar.as_mut().unwrap().cur.cfg = n - 1;
            self.avatar_apply();
        }
    }

    /// Кнопки окна аватара.
    pub(super) fn avatar_click(&mut self, name: &str) {
        let Some(aw) = self.avatar.as_mut() else { return };
        let (skins, _) = counts(&aw.cur.model);
        match name {
            "btnSkinPrev" => aw.cur.skin = (aw.cur.skin + skins - 1) % skins,
            "btnSkinNext" => aw.cur.skin = (aw.cur.skin + 1) % skins,
            "btnAvatarRandom" => aw.cur = random(&aw.models, &mut aw.rand),
            "btnAvatarOk" => return self.avatar_done(true),
            _ => return,
        }
        self.avatar_apply();
    }

    /// Модель выбрана в списке: облик и скин — первые.
    pub(super) fn avatar_pick(&mut self, i: usize) {
        let Some(aw) = self.avatar.as_mut() else { return };
        if let Some(m) = aw.models.get(i) {
            aw.cur = Avatar { model: m.clone(), skin: 0, cfg: 0 };
        }
        self.avatar_apply();
    }

    /// Окно закрылось: «Готово» и Enter запоминают аватар в профиле, Esc — нет.
    pub(super) fn avatar_done(&mut self, keep: bool) {
        if keep {
            if let Some(aw) = self.avatar.as_ref() {
                self.settings.coop_avatar = aw.cur.text();
                self.save_settings();
            }
        }
        self.hide(Top::Avatar);
        if let Some((d, _)) = self.difficulty.filter(|_| self.shown.contains(&Top::Difficulty)) {
            let root = self.ui.root;
            self.ui.wnds[d].parent = Some(root);
            self.ui.wnds[root].children.insert(0, d);
        }
        self.update_new_game();
    }

    /// Кадр окна аватара и портретов меню паузы.
    pub(super) fn avatar_frame(&mut self) {
        if self.top() == Some(Top::Avatar) {
            self.avatar_typed();
            if let Some(aw) = self.avatar.as_mut() {
                if let Some(v) = aw.view.as_mut() {
                    v.npc_update(&mut aw.rand);
                    v.tick(&mut self.ui);
                }
            }
        }
        if self.top() == Some(Top::Game) {
            let rand = &mut self.avatar.as_mut().map(|a| a.rand.clone());
            for p in &mut self.portraits {
                if let Some(r) = rand.as_mut() {
                    p.npc_update(r);
                }
                p.tick(&mut self.ui);
            }
        }
    }

    /// Портрет игрока в меню паузы: окно по образцу портрета титров в `r`, модель аватара (поясной кадр, как портреты
    /// в баре — `ModelWnd::npc`). Аватара нет или модели нет — пустое место.
    pub(super) fn avatar_portrait(&mut self, avatar: &str, r: Rect, parent: usize) {
        let Some(p) = self.credits.as_ref().and_then(|c| c.portrait.as_ref()).map(|p| p.wnd) else { return };
        let Some(a) = Avatar::parse(avatar) else { return };
        let mut c = self.ui.wnds[p].clone();
        (c.children, c.name, c.caption, c.bounds) = (Vec::new(), String::new(), String::new(), r);
        let id = self.ui.add(c, parent);
        self.ui.move_first(parent, id);
        let mut v = ModelWnd::npc(&self.ui, id);
        let mut rand = crate::combat::Rand::new(self.portraits.len() as u32 + 7);
        if v.npc_setup(&a.model, a.skin, a.cfg, &mut rand) {
            self.portraits.push(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_text_roundtrip() {
        let a = Avatar { model: "r2_woman".into(), skin: 3, cfg: 41 };
        assert_eq!(Avatar::parse(&a.text()), Some(a));
        assert_eq!(Avatar::parse("R1_MAN"), Some(Avatar { model: "r1_man".into(), skin: 0, cfg: 0 }));
        assert_eq!(Avatar::parse(""), None);
        assert_eq!(title("r1_man"), "Мужчина (r1)");
        assert_eq!(title("mask_lisa"), "Маска: lisa");
    }

    #[test]
    fn human_models_and_counts_from_game() {
        let game = Game::open(Game::locate(None).expect("папка игры")).expect("игра");
        super::super::super::model::register(&game);
        let list = models(&game);
        assert!(list.iter().any(|m| m == "r1_man") && list.iter().any(|m| m == "mask_lisa"), "{list:?}");
        assert!(list.iter().position(|m| m == "r4_man") < list.iter().position(|m| m.starts_with("mask_")));
        let (skins, cfgs) = counts("r1_man");
        assert!(skins >= 1 && cfgs > 1, "у жителя обликов много: {cfgs}");
        assert_eq!(counts("нет_такой"), (1, 1));
        let mut r = crate::combat::Rand::new(5);
        let a = random(&list, &mut r);
        let (s, c) = counts(&a.model);
        assert!(list.contains(&a.model) && a.skin < s && a.cfg < c);
    }
}
