//! Окно сообщения триггера хоста, выполняемого от лица гостя (решение пользователя 27.10.2026, issue #34): машина гостя
//! въехала в локацию выезда — хост выполняет триггер выезда от его лица (`script::Shared::acting`), и «Выехать?»
//! (`SpawnMessageBox`) спрашивает гостя, а не хоста. Хост окно у себя не показывает и мир не останавливает
//! (`Script::waiting_remote`), повторяет вопрос раз в `ASK_EVERY`, пока гость не ответит; ушёл гость или молчит
//! `ASK_GIVE_UP` — ответ «Нет». Гость показывает окно как своё и шлёт хосту номер кнопки.

use super::Drive;
use crate::net;

/// Как часто хост повторяет вопрос гостю, с.
const ASK_EVERY: f64 = 1.0;
/// Сколько хост ждёт ответа гостя, прежде чем ответить за него «Нет», с.
const ASK_GIVE_UP: f64 = 60.0;
/// «Нет» окна сообщения.
const NO: i32 = 2;

/// Вопрос хоста гостю: кому, номер, текст, кнопки, когда задан и когда повторён.
#[derive(Clone, Debug)]
pub struct AskOut {
    pub to: net::NetId,
    pub seq: u32,
    pub text: String,
    pub buttons: u32,
    pub since: f64,
    pub sent: f64,
}

impl Drive {
    /// Хост: окно, о котором просит триггер от лица гостя, — ему (`take_ask`): `true` — забрано.
    pub(super) fn net_ask_out(&mut self, ask: &crate::script::Ask) -> bool {
        let Some(vehicle) = ask.remote else { return false };
        let to = self.ghosts.iter().find(|g| g.entity == Some(vehicle) && g.key == 0 && !g.gone).map(|g| g.id);
        let Some(role) = self.net.as_mut().filter(|r| r.host) else { return false };
        let Some(to) = to else {
            println!("сеть: окно {} — игрока уже нет, ответ «Нет»", ask.id);
            self.answer(NO);
            return true;
        };
        role.ask_seq = role.ask_seq.wrapping_add(1);
        println!("сеть: окно {} — спрашиваю {to}", ask.id);
        role.ask_out = Some(AskOut { to, seq: role.ask_seq, text: ask.text.clone(), buttons: ask.buttons, since: role.now, sent: f64::MIN });
        true
    }

    /// Хост, каждый кадр: вопрос гостю, если пора повторить (`None` — нечего слать). Гость ушёл или молчит слишком
    /// долго — ответ «Нет».
    pub fn net_ask_due(&mut self, guests: &[net::NetId]) -> Option<AskOut> {
        let role = self.net.as_mut().filter(|r| r.host)?;
        let a = role.ask_out.clone()?;
        if !guests.contains(&a.to) || role.now - a.since > ASK_GIVE_UP {
            println!("сеть: {} не ответил — «Нет»", a.to);
            role.ask_out = None;
            self.answer(NO);
            return None;
        }
        if role.now - a.sent < ASK_EVERY {
            return None;
        }
        role.ask_out.as_mut().unwrap().sent = role.now;
        Some(a)
    }

    /// Хост: ответ гостя `from` на вопрос `seq` — ждущему триггеру.
    pub(super) fn net_answer_in(&mut self, from: net::NetId, seq: u32, r: i32) {
        let Some(role) = self.net.as_mut().filter(|r| r.host) else { return };
        if !role.ask_out.as_ref().is_some_and(|a| a.to == from && a.seq == seq) {
            return;
        }
        role.ask_out = None;
        println!("сеть: {from} ответил {r}");
        self.answer(r);
    }

    /// Гость: вопрос хоста — окном, как своё (повтор того же номера, уже показанного или отвеченного, — нет).
    pub(super) fn net_ask_in(&mut self, seq: u32, text: String, buttons: u32) {
        let Some(role) = self.net.as_mut().filter(|r| !r.host) else { return };
        if role.ask_in == Some(seq) || role.ask_done == Some(seq) {
            return;
        }
        role.ask_in = Some(seq);
        println!("сеть: хост спрашивает: {text}");
        if let Some(s) = self.script.as_ref() {
            s.shared.borrow_mut().ask = Some(crate::script::Ask { id: -1, text, buttons, pause: false, remote: None });
        }
    }

    /// Гость: ответ окна на вопрос хоста (`answer`): `true` — это был он, ответ уйдёт хосту.
    pub(super) fn net_answer_out(&mut self, r: i32) -> bool {
        let Some(role) = self.net.as_mut().filter(|r| !r.host) else { return false };
        let Some(seq) = role.ask_in.take() else { return false };
        role.ask_done = Some(seq);
        role.answers_out.push((seq, r));
        true
    }

    /// Хост: скрипт двигает машину другого игрока (`id` — её объект реестра): своё тело призрака не трогаем (его ставит
    /// поза владельца), а место и курс уходят владельцу безопасной расстановкой (`Place`). `true` — это машина игрока.
    pub(super) fn net_remote_move(&mut self, id: i32, pos: Option<glam::Vec3>, rot: Option<glam::Quat>) -> bool {
        let Some(g) = self.ghosts.iter().find(|g| g.entity == Some(id) && g.key == 0 && !g.gone) else { return false };
        let (owner, last) = (g.id, g.last().map(|p| (glam::Vec3::from_array(p.pos), glam::Quat::from_array(p.rot))));
        let Some(role) = self.net.as_mut().filter(|r| r.host) else { return false };
        let (mut at, mut face) = last.unwrap_or((glam::Vec3::ZERO, glam::Quat::IDENTITY));
        if let Some(i) = role.place_forced.iter().position(|s| s.0 == owner) {
            let (_, p, yaw) = role.place_forced.remove(i);
            (at, face) = (glam::Vec3::from_array(p), glam::Quat::from_rotation_y(yaw.to_radians()));
        }
        at = pos.unwrap_or(at);
        face = rot.unwrap_or(face);
        let fwd = face * glam::Vec3::Z;
        let yaw = fwd.x.atan2(fwd.z).to_degrees();
        println!("сеть: скрипт ставит машину {owner} в ({:.1} {:.1}), курс {yaw:.0}", at.x, at.z);
        role.place_forced.push((owner, at.to_array(), yaw));
        true
    }

    /// Гость: ответы и отмена переезда — хосту (зовёт `sim::Net` после шага).
    pub fn net_take_answers(&mut self) -> (Vec<(u32, i32)>, bool) {
        let Some(role) = self.net.as_mut() else { return (Vec::new(), false) };
        (std::mem::take(&mut role.answers_out), std::mem::take(&mut role.pass_cancel_out))
    }
}
