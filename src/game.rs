//! Установка игры: корень с папкой `data` и общие реестры, не зависящие от карты.

use crate::formats::xml;
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Game {
    /// Папка, в которой лежит `data`.
    pub root: PathBuf,
    /// id модели (в нижнем регистре) -> путь к `.gam` от корня игры.
    models: HashMap<String, String>,
    /// Имя прототипа (в нижнем регистре) -> его описание из `gamedata/gameobjects`.
    prototypes: HashMap<String, xml::Element>,
    /// Имя общей текстуры (в нижнем регистре) -> путь от корня игры, из `ModelTextures.xml`.
    textures: HashMap<String, String>,
}

impl Game {
    /// Найти корень: явный путь, иначе текущая папка и папка exe с их родителями.
    pub fn locate(explicit: Option<&Path>) -> Result<PathBuf> {
        let mut starts: Vec<PathBuf> = Vec::new();
        if let Some(p) = explicit {
            starts.push(p.to_path_buf());
        } else {
            starts.extend(std::env::current_dir().ok());
            starts.extend(std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)));
        }
        for start in &starts {
            for dir in start.ancestors() {
                if dir.join("data/maps").is_dir() {
                    return Ok(dir.to_path_buf());
                }
            }
        }
        bail!("не найдена папка игры (нужна data/maps); укажите её через --game <путь>")
    }

    pub fn open(root: PathBuf) -> Result<Self> {
        let mut models = HashMap::new();
        let registry = xml::load(&root.join("data/models/animmodels.xml"))?;
        for m in registry.children_named("model") {
            if let (Some(id), Some(file)) = (m.attr("id"), m.attr("file")) {
                // Повтор id: движок берёт первую запись.
                models.entry(id.to_ascii_lowercase()).or_insert_with(|| file.to_string());
            }
        }

        let mut prototypes = HashMap::new();
        if let Ok(dir) = std::fs::read_dir(root.join("data/gamedata/gameobjects")) {
            for entry in dir.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")) {
                    match xml::load(&path) {
                        Ok(doc) => collect_prototypes(&doc, &mut prototypes),
                        Err(e) => eprintln!("{}: {e:#}", path.display()),
                    }
                }
            }
        }
        // Общие текстуры лежат не рядом с моделью, а по адресу из этого списка; повтор имени
        // перекрывает предыдущую запись.
        let mut textures = HashMap::new();
        if let Ok(doc) = xml::load(&root.join("data/models/modeltextures.xml")) {
            for f in doc.children_named("file") {
                if let (Some(name), Some(path)) = (f.attr("name"), f.attr("path")) {
                    textures.insert(name.to_ascii_lowercase(), path.to_string());
                }
            }
        }
        Ok(Self { root, models, prototypes, textures })
    }

    /// Путь из данных игры (`data\models\x.gam`) в путь на диске.
    pub fn resolve(&self, game_path: &str) -> PathBuf {
        self.root.join(game_path.replace('\\', "/"))
    }

    pub fn model_file(&self, id: &str) -> Option<PathBuf> {
        self.models.get(&id.to_ascii_lowercase()).map(|f| self.resolve(f))
    }

    /// Где лежит текстура модели: по общему списку, иначе рядом с файлом модели.
    pub fn texture_path(&self, model_dir: &Path, file: &str) -> PathBuf {
        match self.textures.get(&file.to_ascii_lowercase()) {
            Some(path) => self.resolve(path),
            None => model_dir.join(file),
        }
    }

    pub fn prototype(&self, name: &str) -> Option<&xml::Element> {
        self.prototypes.get(&name.to_ascii_lowercase())
    }

    /// Прототип и его предки по `ParentPrototype`, от самого прототипа к корню.
    pub fn prototype_chain(&self, name: &str) -> Vec<&xml::Element> {
        let mut chain = Vec::new();
        let mut current = self.prototype(name);
        while let Some(proto) = current {
            if chain.len() >= 16 {
                break; // цикл в данных
            }
            chain.push(proto);
            current = proto.attr("ParentPrototype").and_then(|p| self.prototype(p));
        }
        chain
    }

    /// Атрибут прототипа с наследованием: свой, иначе ближайшего предка.
    pub fn prototype_attr(&self, name: &str, attr: &str) -> Option<&str> {
        self.prototype_chain(name).into_iter().find_map(|p| p.attr(attr))
    }

    pub fn prototype_f32(&self, name: &str, attr: &str) -> Option<f32> {
        self.prototype_attr(name, attr)?.trim().parse().ok()
    }

    pub fn prototype_model(&self, prototype: &str) -> Option<&str> {
        self.prototype_attr(prototype, "ModelFile").filter(|m| !m.is_empty())
    }
}

fn collect_prototypes(el: &xml::Element, out: &mut HashMap<String, xml::Element>) {
    if el.name.eq_ignore_ascii_case("Prototype") {
        if let Some(name) = el.attr("Name") {
            out.entry(name.to_ascii_lowercase()).or_insert_with(|| el.clone());
        }
    }
    for child in &el.children {
        collect_prototypes(child, out);
    }
}
