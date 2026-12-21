//! Разговоры с людьми: реплики (`RepliesManager`, `Reply` из `uimisc/reply.cpp`) и ход разговора
//! (`ConversationWnd` из `townwindows/conversationwnd.cpp`) без окон — окна у интерфейса
//! (`ui/bar.rs`).
//!
//! Реплика — узел `Reply` файлов `pathToDialogs` и `pathToDynamicDialogs` из `config.cfg`: имя,
//! текст, чья (`NPC` или `PLAYER`), условие и скрипт на Lua, имена следующих реплик. Разговор
//! начинается с первой подходящей реплики человека из его приветствий (`helloReplyNames`; у
//! бармена — случайной, а без приветствий — из `Dynamic00`, `Dynamic01`…), игрок выбирает из
//! подходящих следующих реплик, человек отвечает первой подходящей следующей репликой, и так
//! пока скрипт не скажет `EndConversation()`.

use crate::formats::xml;
use crate::game::Game;
use crate::script::{MsgParam, Script, TALK_EXIT, TALK_QUESTS, TALK_START};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Player,
    Npc,
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub name: String,
    pub text: String,
    pub role: Role,
    pub condition: String,
    pub result: String,
    pub next: Vec<String>,
}

/// Все реплики игры по имени (`RepliesManager::m_replies`).
#[derive(Default)]
pub struct Replies {
    map: HashMap<String, Reply>,
}

impl Replies {
    /// `RepliesManager::Init`: общий файл и файл динамических реплик; при повторе имени остаётся
    /// первая реплика.
    pub fn load(game: &Game) -> Replies {
        let mut r = Replies::default();
        for (key, default) in [("pathToDialogs", "data\\if\\diz\\DialogsGlobal.xml"), ("pathToDynamicDialogs", "data\\if\\diz\\DynamicDialogsGlobal.xml")] {
            let path = game.config_str(key).unwrap_or(default).replace('\\', "/");
            match xml::load(&game.root.join(&path)) {
                Ok(doc) => r.add(&doc),
                // Файла нет — не беда (`LoadFromXml` отвечает «успех»).
                Err(e) => println!("реплики: {path}: {e:#}"),
            }
        }
        r
    }

    /// Реплики из разобранного файла (`<DialogsResource><Reply …/>`).
    pub fn add(&mut self, doc: &xml::Element) {
        let root = if doc.name == "DialogsResource" { Some(doc) } else { doc.child("DialogsResource") };
        let Some(root) = root else { return };
        let mut dup = 0;
        for n in root.children_named("Reply") {
            let Some(name) = n.attr("name").filter(|s| !s.is_empty()) else { continue };
            // `Str2Role`: что не `PLAYER` и не `NPC` — реплика не грузится.
            let role = match n.attr("role").unwrap_or("") {
                "PLAYER" => Role::Player,
                "NPC" => Role::Npc,
                _ => continue,
            };
            // `ReplaceQuates`: одинарные кавычки — двойными.
            let script = |a: &str| n.attr(a).unwrap_or("").replace('\'', "\"");
            let reply = Reply {
                name: name.to_string(),
                text: n.attr("text").unwrap_or("").to_string(),
                role,
                condition: script("scriptCondition"),
                result: script("scriptResult"),
                next: n.attr("nextReplies").map_or(Vec::new(), |s| s.split_whitespace().map(str::to_string).collect()),
            };
            if self.map.contains_key(name) {
                dup += 1;
                continue;
            }
            self.map.insert(name.to_string(), reply);
        }
        if dup > 0 {
            println!("реплики: {dup} повторов имени, оставлены первые");
        }
    }

    pub fn get(&self, name: &str) -> Option<&Reply> {
        self.map.get(name)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// `GetAllFitReplies`: реплики из списка нужной роли, чьё условие выполнено, по порядку.
    pub fn all_fit(&self, names: &[String], role: Role, npc: i32, script: &Script) -> Vec<&Reply> {
        names.iter().filter_map(|n| self.get(n)).filter(|r| r.role == role && script.reply_condition(&r.condition, npc)).collect()
    }

    /// `GetFirstFitReply`: первая подходящая — дальше условия не проверяются.
    pub fn first_fit(&self, names: &[String], role: Role, npc: i32, script: &Script) -> Option<&Reply> {
        names.iter().filter_map(|n| self.get(n)).find(|r| r.role == role && script.reply_condition(&r.condition, npc))
    }

    /// `GetRandomFitReply`: случайная из подходящих (`rand() % число`).
    pub fn random_fit(&self, names: &[String], role: Role, npc: i32, script: &Script) -> Option<&Reply> {
        let fit = self.all_fit(names, role, npc, script);
        if fit.is_empty() {
            return None;
        }
        let i = script.shared.borrow_mut().rand.next() as usize % fit.len();
        Some(fit[i])
    }

    /// `GetAllHelloReplyNamesForDynamicNpc`: `Dynamic00`, `Dynamic01`… пока такие есть.
    fn dynamic_hellos(&self) -> Vec<String> {
        (0..).map(|i| format!("Dynamic{i:02}")).take_while(|n| self.map.contains_key(n)).collect()
    }

    /// `GetFirstNpcReply`: посетитель — первая подходящая из приветствий; бармен — случайная из
    /// приветствий, а без них — из динамических.
    pub fn first_npc_reply(&self, npc: i32, script: &Script) -> Option<&Reply> {
        let (barman, mut hello) = {
            let sh = script.shared.borrow();
            let n = sh.world.npcs.get(&npc)?;
            (n.barman, n.hello.clone())
        };
        if !barman {
            return self.first_fit(&hello, Role::Npc, npc, script);
        }
        if hello.is_empty() {
            hello = self.dynamic_hellos();
        }
        self.random_fit(&hello, Role::Npc, npc, script)
    }

    /// `GetPlayerRequestForDynamicQuest`: тема поручения — случайная подходящая из
    /// `<первая реплика>_<Вид>00`, `…01`… пока такие есть.
    pub fn request_for_dynamic(&self, npc: i32, kind: crate::dynquests::Type, script: &Script) -> Option<&Reply> {
        let first = self.first_npc_reply(npc, script)?.name.clone();
        let names: Vec<String> = (0..).map(|i| format!("{first}_{}{i:02}", kind.suffix())).take_while(|n| self.map.contains_key(n)).collect();
        self.random_fit(&names, Role::Player, npc, script)
    }
}

/// Ответ игрока (`PlayerReplyButton`): реплика, текст с номером («1. …»), тема поручения и её
/// параметры для подстановки (`FormatStringForDynamicQuest`) — подставляет окно.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub name: String,
    pub text: String,
    pub quest: Option<i32>,
    pub params: Vec<MsgParam>,
}

/// Идущий разговор (`ConversationWnd`): человек, его реплика на экране и ответы игрока.
#[derive(Clone, Debug, Default)]
pub struct Conversation {
    pub npc: i32,
    pub npc_text: String,
    /// Параметры текста человека, если выбрана тема поручения (`m_curDynamicQuest`).
    pub npc_params: Vec<MsgParam>,
    /// Ответы игрока по порядку.
    pub answers: Vec<Answer>,
    /// Выбранная тема поручения (`m_curDynamicQuest`).
    pub dyn_quest: Option<i32>,
    /// Флаги последнего скрипта (`m_scriptFlags`).
    pub flags: u32,
}

/// Чем кончился шаг разговора.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Разговор идёт, окно показывает реплику и ответы.
    Going,
    /// Разговор не начался (`UpdateOnSetNpcReply` без реплики) — окна нет.
    NotStarted,
    /// Ответов нет (`abnormal end of conversation`): окно чистится, но не закрывается — как в
    /// оригинале, где без флага конца никто его не убирает.
    Abnormal,
    /// Скрипт велел кончить (`EndConversation`), начать другой (`TalkWithNpcDlg:Show`) или
    /// выехать из города — это решает окно по флагам.
    Exit,
}

impl Conversation {
    /// `UpdateOnBeginConversation`: первая реплика человека; бармен запоминает выбранное
    /// приветствие (`SetHelloReplyNames`), чтобы до конца разговора оно не менялось.
    pub fn begin(replies: &Replies, script: &Script, npc: i32) -> (Conversation, Outcome) {
        // `StartConversation` ставит флаг начала; скрипт первой реплики его сбрасывает.
        let mut c = Conversation { npc, flags: TALK_START, ..Default::default() };
        script.shared.borrow_mut().talk.dyn_quest = None;
        let first = replies.first_npc_reply(npc, script).cloned();
        let Some(first) = first else { return (c, Outcome::NotStarted) };
        {
            let mut sh = script.shared.borrow_mut();
            if let Some(n) = sh.world.npcs.get_mut(&npc).filter(|n| n.barman) {
                n.hello = vec![first.name.clone()];
            }
        }
        let out = c.set_npc_reply(replies, script, &first);
        (c, out)
    }

    /// `UpdateOnSetNpcReply`: текст человека, его скрипт, ответы игрока (после меню квестов
    /// прежние строки остаются).
    fn set_npc_reply(&mut self, replies: &Replies, script: &Script, reply: &Reply) -> Outcome {
        self.npc_text = reply.text.clone();
        self.npc_params = self.dyn_quest.and_then(|q| script.shared.borrow().world.dynamic.get(q).map(|q| q.params())).unwrap_or_default();
        self.run(script, &reply.result);
        if self.flags & TALK_EXIT != 0 {
            return Outcome::Exit;
        }
        // Без меню квестов строки чистит `SetUpForNpcReply`, с ним — `SetUpForDynamicQuestThemes`
        // (из скрипта реплики), который ставит темы поручений города; ответы идут после тем.
        if self.flags & TALK_QUESTS != 0 {
            self.themes(replies, script);
        } else {
            self.answers.clear();
        }
        let next = replies.all_fit(&reply.next, Role::Player, self.npc, script);
        if next.is_empty() {
            println!("разговор: ответов нет после реплики {}", reply.name);
            self.clear();
            return Outcome::Abnormal;
        }
        let base = self.answers.len();
        for (i, r) in next.iter().enumerate() {
            self.answers.push(Answer { name: r.name.clone(), text: format!("{}. {}", base + i + 1, r.text), ..Default::default() });
        }
        Outcome::Going
    }

    /// `SetUpForDynamicQuestThemes`: темы невзятых поручений города бармена по номерам квестов;
    /// охота перед показом пересчитывает награду; поручение без темы пропускается.
    fn themes(&mut self, replies: &Replies, script: &Script) {
        self.answers.clear();
        let quests = {
            let sh = script.shared.borrow();
            let w = &sh.world;
            if !w.npcs.get(&self.npc).is_some_and(|n| n.barman) {
                return;
            }
            let Some(town) = crate::dynquests::npc_town(w, self.npc) else { return };
            w.dynamic.town_quests(town)
        };
        for q in quests {
            let kind = {
                let sh = script.shared.borrow();
                match sh.world.dynamic.get(q).filter(|q| q.status == crate::dynquests::Status::NotTaken) {
                    Some(q) => q.kind,
                    None => continue,
                }
            };
            crate::dynquests::before_show(&mut script.shared.borrow_mut(), q);
            let Some(r) = replies.request_for_dynamic(self.npc, kind, script) else { continue };
            let params = script.shared.borrow().world.dynamic.get(q).map(|q| q.params()).unwrap_or_default();
            let n = self.answers.len();
            self.answers.push(Answer { name: r.name.clone(), text: format!("{}. {}", n + 1, r.text), quest: Some(q), params });
        }
    }

    /// `UpdateOnSelectPlayerReply`: скрипт ответа, затем первая подходящая реплика человека.
    pub fn select(&mut self, replies: &Replies, script: &Script, idx: usize) -> Outcome {
        let Some(answer) = self.answers.get(idx).cloned() else { return Outcome::Going };
        // Тема поручения у бармена становится нынешним квестом разговора.
        if let Some(q) = answer.quest.filter(|_| script.shared.borrow().world.npcs.get(&self.npc).is_some_and(|n| n.barman)) {
            self.dyn_quest = Some(q);
            script.shared.borrow_mut().talk.dyn_quest = Some(q);
        }
        let Some(reply) = replies.get(&answer.name).cloned() else { return Outcome::Going };
        self.run(script, &reply.result);
        if self.flags & TALK_EXIT != 0 {
            return Outcome::Exit;
        }
        let next = replies.first_fit(&reply.next, Role::Npc, self.npc, script).cloned();
        match next {
            Some(n) => self.set_npc_reply(replies, script, &n),
            None => {
                println!("разговор: человек не отвечает на реплику {}", reply.name);
                self.clear();
                Outcome::Abnormal
            }
        }
    }

    /// `ConversationWnd::ExecuteScript`: флаги сбрасываются, потом скрипт.
    fn run(&mut self, script: &Script, code: &str) {
        script.shared.borrow_mut().talk.flags = 0;
        script.reply_script(code, self.npc);
        self.flags = script.shared.borrow().talk.flags;
    }

    /// `GameDataClear`: текст и ответы пусты.
    fn clear(&mut self) {
        self.npc_text.clear();
        self.npc_params.clear();
        self.answers.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::{TALK_END, TALK_EXIT};
    use crate::world::World;

    fn south() -> (Game, Script, i32) {
        let root = crate::test_snapshot();
        let game = Game::open(root).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let world = World::load(&game, &dir, "r1m1", 4096.0);
        let barman = world.find("TheTown_Bar_Barman").expect("бармен Южного");
        let script = Script::new(&game.root, world, &dir).expect("скрипты");
        (game, script, barman)
    }

    /// Бармен Южного без динамических квестов: «Приветствую тебя, путник.», один ответ
    /// «Какие новости?», на «Жаль…» разговор кончается `EndConversation()`.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn south_barman() {
        let (game, script, barman) = south();
        let replies = Replies::load(&game);
        let bar = script.shared.borrow().world.get(barman).and_then(|e| e.parent).unwrap();
        assert!(script.shared.borrow().world.bar_npcs(bar).contains(&barman));
        let (mut c, out) = Conversation::begin(&replies, &script, barman);
        assert_eq!(out, Outcome::Going);
        assert_eq!(c.npc_text, "Приветствую тебя, путник.");
        assert_eq!(c.answers.iter().map(|a| a.text.as_str()).collect::<Vec<_>>(), ["1. Какие новости?"]);
        // Выбранное приветствие бармен запомнил.
        assert_eq!(script.shared.borrow().world.npcs[&barman].hello, ["Dynamic00"]);
        assert_eq!(c.select(&replies, &script, 0), Outcome::Going);
        println!("{} / {:?}", c.npc_text, c.answers);
        assert_eq!(c.answers.len(), 1);
        assert_eq!(c.select(&replies, &script, 0), Outcome::Exit);
        assert_eq!(c.flags & TALK_EXIT, TALK_END);
    }

    /// Бармен с поручением города: тема «Есть ли для меня работа?» перед обычными ответами, текст
    /// человека — с данными квеста, согласие берёт квест и кончает разговор.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn barman_dynamic_quest() {
        let (game, script, barman) = south();
        let replies = Replies::load(&game);
        let (town, oil) = {
            let sh = script.shared.borrow();
            (sh.world.find("TheTown").unwrap(), sh.world.find("TheOilVillage").unwrap())
        };
        let q = crate::dynquests::create(&mut script.shared.borrow_mut(), crate::dynquests::Type::Reach, oil, town).unwrap();
        let (mut c, out) = Conversation::begin(&replies, &script, barman);
        assert_eq!(out, Outcome::Going);
        let texts: Vec<&str> = c.answers.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(texts, ["1. Есть ли для меня работа?", "2. Кажется, я ошибся дверью."]);
        assert_eq!(c.answers[0].quest, Some(q));
        assert_eq!(c.select(&replies, &script, 0), Outcome::Going);
        assert_eq!(c.dyn_quest, Some(q));
        assert!(c.npc_text.contains("%2n") && c.npc_text.contains("%3d"), "{}", c.npc_text);
        assert_eq!(c.npc_params.len(), 3);
        assert_eq!(c.answers.iter().map(|a| a.text.as_str()).collect::<Vec<_>>(), ["1. Конечно, я согласен.", "2. Я предпочту отказаться."]);
        assert_eq!(c.select(&replies, &script, 0), Outcome::Exit);
        assert_eq!(script.shared.borrow().world.dynamic.get(q).unwrap().status, crate::dynquests::Status::Processing);
        // Взятое поручение больше не предлагается: только «Какие новости?».
        let (c, _) = Conversation::begin(&replies, &script, barman);
        assert_eq!(c.answers.iter().map(|a| a.text.as_str()).collect::<Vec<_>>(), ["1. Какие новости?"]);
    }

    /// Серго в Южном (`Buyer_Quest1`): с взятым квестом — приветствие о посылке, три ответа,
    /// квест выполнен, взят `TalkWithFather_Quest`, разговор кончается.
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn south_sergo() {
        let (game, script, _) = south();
        let replies = Replies::load(&game);
        let buyer = script.shared.borrow().world.find("Buyer").unwrap();
        assert_eq!(Conversation::begin(&replies, &script, buyer).1, Outcome::NotStarted, "без квеста Серго молчит");
        script.exec("TakeQuest('Buyer_Quest1')");
        let (mut c, out) = Conversation::begin(&replies, &script, buyer);
        assert_eq!(out, Outcome::Going);
        assert!(c.npc_text.starts_with("Кто здесь у нас?"), "{}", c.npc_text);
        assert_eq!(c.select(&replies, &script, 0), Outcome::Going);
        assert_eq!(c.select(&replies, &script, 0), Outcome::Going);
        assert_eq!(c.select(&replies, &script, 0), Outcome::Exit);
        assert!(script.quests.is_complete("Buyer_Quest1"));
        assert!(script.quests.is_taken("TalkWithFather_Quest"));
    }

    /// Условия с `GetCurNpc()`, счётчик разговоров из скрипта ответа, ответ без условия и с
    /// ложным условием, `LeaveTown` из скрипта, ошибка в условии (реплика проходит).
    #[test]
    #[ignore = "фиксированный снимок ComRem, см. CLAUDE.md"]
    fn scripted_replies() {
        let (_, script, barman) = south();
        let buyer = script.shared.borrow().world.find("Buyer").unwrap();
        let mut replies = Replies::default();
        let doc = xml::parse(
            r#"<DialogsResource>
            <Reply name="t_hello0" text="Первый раз?" role="NPC" scriptCondition="GetCurNpc():GetSpokenCount() == 0" nextReplies="t_yes t_no t_err t_bad" />
            <Reply name="t_hello1" text="Снова ты." role="NPC" scriptCondition="GetCurNpc():GetSpokenCount() > 0" nextReplies="t_bye" />
            <Reply name="t_yes" text="Да." role="PLAYER" scriptResult="GetCurNpc():SetSpokenCount(1)" nextReplies="t_npc_ok" />
            <Reply name="t_no" text="Нет." role="PLAYER" scriptCondition="1 == 2" />
            <Reply name="t_err" text="С ошибкой." role="PLAYER" scriptCondition="NoSuchFunction('x')" />
            <Reply name="t_bad" text="Не та роль." role="NPC" />
            <Reply name="t_npc_ok" text="Запомню." role="NPC" nextReplies="t_bye" />
            <Reply name="t_bye" text="Пока." role="PLAYER" scriptResult="MotherPanel:LeaveTown(true); EndConversation()" />
            </DialogsResource>"#,
        )
        .unwrap();
        replies.add(&doc);
        script.shared.borrow_mut().world.npcs.get_mut(&buyer).unwrap().hello = vec!["t_hello0".into(), "t_hello1".into()];
        let (mut c, out) = Conversation::begin(&replies, &script, buyer);
        assert_eq!(out, Outcome::Going);
        assert_eq!(c.npc_text, "Первый раз?");
        let texts: Vec<&str> = c.answers.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(texts, ["1. Да.", "2. С ошибкой."]);
        assert_eq!(c.select(&replies, &script, 0), Outcome::Going);
        assert_eq!(c.npc_text, "Запомню.");
        assert_eq!(script.shared.borrow().world.npcs[&buyer].spoken, 1);
        assert_eq!(c.select(&replies, &script, 0), Outcome::Exit);
        assert_eq!(script.shared.borrow_mut().talk.leave_town.take(), Some(true));
        // Второй разговор начинается с другого приветствия.
        let (c, _) = Conversation::begin(&replies, &script, buyer);
        assert_eq!(c.npc_text, "Снова ты.");
        // Бармен без приветствий — динамические; посетитель без подходящих — не говорит.
        assert!(replies.first_npc_reply(barman, &script).is_none(), "в этих репликах нет Dynamic00");
        script.shared.borrow_mut().world.npcs.get_mut(&buyer).unwrap().hello = vec!["t_hello0".into()];
        assert_eq!(Conversation::begin(&replies, &script, buyer).1, Outcome::NotStarted);
    }
}
