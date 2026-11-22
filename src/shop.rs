//! Торговля города: товары магазина и мастерской (`Article`, `Workshop` оригинала: `article.cpp`,
//! `workshop.cpp`, `Town::_InitializeWorkshops`) и цены (`guihelper.cpp`).
//!
//! Товар (`Article`) — прототип, базовая цена, разброс, три множителя цены (случайный, внешний,
//! текущий), вывоз (`Export`: город продаёт игроку) и ввоз (`Import`: город покупает), сколько его
//! есть и в каких пределах. Цена плавает со спросом: чем больше товара на складе, тем дешевле —
//! множитель от 5/3 при пустом складе до 1/3 при полном. Раз в `RegenerationPeriod` секунд
//! ввозимого становится на штуку меньше (город его расходует), вывозимого — на штуку больше
//! (город его производит).
//!
//! Город платит за товар `getBuyPrice`: не ввозимый — за треть цены. Отказа «не покупает» в игре
//! по сути нет: он бывает только у города без магазина, а у товара без `Import` лишь втрое ниже
//! цена. Продаёт город `getSellPrice`, и только вывозимое (иначе — «не продаётся»).

use crate::combat::Rand;
use crate::formats::xml;
use crate::game::Game;
use crate::world::{Counter, World};
use std::collections::BTreeMap;

/// Цена не продаётся городом (`PRICE_NOT_SELLED_BY_TOWN`) и не покупается им (`PRICE_NOT_BUYED_BY_TOWN`).
pub const NOT_SELLED: i32 = -3;
pub const NOT_BUYED: i32 = -2;

/// Классы, которые торгует магазин (`Ware`, `Gadget`, орудия), и мастерская (части машин, машины)
/// — `Town::GetWorkshopByPrototypeId` по `IsPrototypeOf`.
const SHOP_CLASSES: &[&str] = &[
    "Ware", "Gadget", "BulletLauncher", "RocketLauncher", "RocketVolleyLauncher", "PlasmaBunchLauncher", "ThunderboltLauncher",
    "Mortar", "MortarVolleyLauncher", "CompoundGun",
];
const WORKSHOP_CLASSES: &[&str] = &["Cabin", "Basket", "Vehicle", "Chassis"];

/// Цена целым (`GetIntPrice`): округление к ближайшему (`fistp`), не меньше 1.
pub fn int_price(price: f32) -> i32 {
    if price >= 1.0 {
        price.round_ties_even() as i32
    } else {
        1
    }
}

#[derive(Clone, Debug)]
pub struct Article {
    pub proto: String,
    base_price: u32,
    dispersion: f32,
    external: f32,
    random: f32,
    runtime: f32,
    /// `Export` (`m_Sellable`) и `Import` (`m_Buyable`).
    pub sellable: bool,
    pub buyable: bool,
    pub amount: u32,
    min: i32,
    max: i32,
    /// `adSaturation` и `pdDemand` (иначе постоянные).
    saturation: bool,
    demand: bool,
    period: f32,
    since: f32,
}

impl Article {
    /// `Init0`: пустой товар с периодом из `globalproperties.xml`.
    fn empty(game: &Game, proto: &str) -> Article {
        Article {
            proto: proto.to_ascii_lowercase(),
            base_price: 0,
            dispersion: 0.0,
            external: 1.0,
            random: -1.0,
            runtime: 1.0,
            sellable: false,
            buyable: true,
            amount: 0,
            min: -1,
            max: -1,
            saturation: false,
            demand: false,
            period: game.article_period,
            since: 0.0,
        }
    }

    /// `ReadFromPrototype`: базовая цена (`Price`) и разброс (у `Ware` — `PriceDispersion`, у
    /// прочих 20%).
    fn read_prototype(&mut self, game: &Game) {
        self.base_price = game.prototype_f32(&self.proto, "Price").unwrap_or(0.0).max(0.0) as u32;
        self.dispersion = if game.prototype_attr(&self.proto, "Class") == Some("Ware") {
            game.prototype_f32(&self.proto, "PriceDispersion").unwrap_or(0.0)
        } else {
            20.0
        };
    }

    /// `ReadDefaultCountFromPrototype`: пределы склада у `Ware` (`MinCount` 0, `MaxCount` 50).
    fn read_counts(&mut self, game: &Game) {
        if game.prototype_attr(&self.proto, "Class") == Some("Ware") {
            self.min = game.prototype_f32(&self.proto, "MinCount").map_or(0, |v| v as i32);
            self.max = game.prototype_f32(&self.proto, "MaxCount").map_or(50, |v| v as i32);
        }
    }

    /// `Init1` и `PostLoad`: случайный множитель цены — в пределах разброса; товар на вывоз или
    /// ввоз — с ценой по спросу и складом, который сам пополняется или расходуется.
    fn finish(&mut self, game: &Game, rand: &mut Rand) {
        self.read_prototype(game);
        if self.random < 0.0 {
            let d = self.dispersion * 0.01;
            self.random = rand.unit() * ((1.0 + d) - (1.0 - d)) + (1.0 - d);
        }
        if self.sellable || self.buyable {
            self.demand = true;
            self.saturation = true;
        }
    }

    /// `Article(protoId)`: товар, которого нет в списке города (все `GOODS`).
    pub fn new(game: &Game, proto: &str, rand: &mut Rand) -> Article {
        let mut a = Article::empty(game, proto);
        a.read_prototype(game);
        a.read_counts(game);
        a.finish(game, rand);
        a
    }

    /// `<Article>` прототипа города (`LoadFromXml`); случайный множитель — в `finish`.
    fn from_xml(game: &Game, el: &xml::Element) -> Option<Article> {
        let proto = el.attr("Prototype")?;
        game.prototype(proto)?;
        let mut a = Article::empty(game, proto);
        let num = |k: &str| el.attr(k).and_then(|v| v.trim().parse::<f32>().ok());
        let flag = |k: &str| el.attr(k).map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"));
        if let Some(v) = num("Dispersion") {
            a.dispersion = v;
        }
        if let Some(v) = num("ExternalPriceCoefficient") {
            a.external = v;
        }
        if let Some(v) = num("RandomPriceCoefficient") {
            a.random = v;
        }
        if let Some(v) = flag("Export") {
            a.sellable = v;
        }
        if let Some(v) = flag("Import") {
            a.buyable = v;
        }
        if let Some(v) = num("Amount").filter(|&v| v >= 0.0) {
            a.amount = v as u32;
        }
        a.read_counts(game);
        if let Some(v) = num("MaxCount") {
            a.max = v as i32;
        }
        if let Some(v) = num("MinCount") {
            a.min = v as i32;
        }
        if let Some(v) = num("AmountDynamic") {
            a.saturation = v as i32 == 1;
        }
        if let Some(v) = num("PriceDynamic") {
            a.demand = v as i32 == 1;
        }
        if let Some(v) = num("RegenerationPeriod") {
            a.period = v;
        }
        if let Some(v) = num("AfterLastRegeneration") {
            a.since = v;
        }
        Some(a)
    }

    /// `Article::SaveToXml`: товар в `Runtime` здания сейва, прототип — номером.
    pub fn save_xml(&self, game: &Game) -> xml::Element {
        let mut n = xml::Element::new("Article");
        n.set("PrototypeId", game.prototype_id(&self.proto).map_or(-1, |i| i as i64))
            .set("BasePrice", self.base_price)
            .set("Dispersion", format!("{:.3}", self.dispersion))
            .set("ExternalPriceCoefficient", format!("{:.3}", self.external))
            .set("RandomPriceCoefficient", format!("{:.3}", self.random))
            .set("Export", self.sellable as i32)
            .set("Import", self.buyable as i32)
            .set("Amount", self.amount)
            .set("MaxCount", self.max)
            .set("MinCount", self.min)
            .set("AmountDynamic", self.saturation as i32)
            .set("PriceDynamic", self.demand as i32)
            .set("RegenerationPeriod", format!("{:.3}", self.period))
            .set("AfterLastRegeneration", format!("{:.3}", self.since));
        n
    }

    /// `Article(xmlFile, node)` из сейва: `Init0` и `LoadFromXml` — числа как записаны, прототип номером.
    pub fn from_save(game: &Game, el: &xml::Element) -> Option<Article> {
        let id = el.attr("PrototypeId")?.trim().parse::<usize>().ok()?;
        let proto = game.prototype_order().get(id)?.clone();
        let mut a = Article::empty(game, &proto);
        let num = |k: &str| el.attr(k).and_then(|v| v.trim().parse::<f32>().ok());
        let flag = |k: &str| el.attr(k).map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"));
        if let Some(v) = num("BasePrice").filter(|&v| v >= 0.0) {
            a.base_price = v as u32;
        }
        if let Some(v) = num("Dispersion") {
            a.dispersion = v;
        }
        if let Some(v) = num("ExternalPriceCoefficient") {
            a.external = v;
        }
        if let Some(v) = num("RandomPriceCoefficient") {
            a.random = v;
        }
        if let Some(v) = flag("Export") {
            a.sellable = v;
        }
        if let Some(v) = flag("Import") {
            a.buyable = v;
        }
        if let Some(v) = num("Amount").filter(|&v| v >= 0.0) {
            a.amount = v as u32;
        }
        a.read_counts(game);
        if let Some(v) = num("MaxCount") {
            a.max = v as i32;
        }
        if let Some(v) = num("MinCount") {
            a.min = v as i32;
        }
        if let Some(v) = num("AmountDynamic") {
            a.saturation = v as i32 == 1;
        }
        if let Some(v) = num("PriceDynamic") {
            a.demand = v as i32 == 1;
        }
        if let Some(v) = num("RegenerationPeriod") {
            a.period = v;
        }
        if let Some(v) = num("AfterLastRegeneration") {
            a.since = v;
        }
        Some(a)
    }

    /// `Article::Update`. Сравнения беззнаковые, как в оригинале: при пределах −1 ввозимое не
    /// расходуется, а вывозимое растёт без конца.
    pub fn update(&mut self, dt: f32) {
        if !self.saturation {
            return;
        }
        self.since += dt;
        if self.since <= self.period {
            return;
        }
        if self.buyable && self.amount > self.min as u32 {
            self.amount -= 1;
        }
        if self.sellable && self.amount < self.max as u32 {
            self.amount += 1;
        }
        self.since = 0.0;
    }

    /// `getFixedPrice`: базовая цена на три множителя.
    fn fixed(&self) -> f32 {
        (self.base_price as f64 * self.runtime as f64 * self.random as f64 * self.external as f64) as f32
    }

    /// `getDemandCoeff`: 5/3 − 4/3 × заполненность склада, не меньше нуля. Разность «сколько есть
    /// минус нижний предел» беззнаковая: товара меньше предела — множитель 0 (цена — 1 монета).
    fn demand_coeff(&self) -> f32 {
        if self.max == self.min {
            return 1.0;
        }
        let fill = if self.demand { (self.amount.wrapping_sub(self.min as u32) as f64 / (self.max - self.min) as f64) as f32 } else { 1.0 };
        (1.666_666_6 - fill * 1.333_333_4).max(0.0)
    }

    /// Сколько город платит (`getBuyPrice`): не ввозимое — треть цены.
    pub fn buy_price(&self) -> i32 {
        let mut price = self.fixed();
        if !self.buyable {
            price *= 0.333_333_34;
        }
        int_price(self.demand_coeff() * price)
    }

    /// Почём город продаёт (`getSellPrice`): не вывозимое — в тысячу раз дороже.
    pub fn sell_price(&self) -> i32 {
        let price = if self.sellable { self.demand_coeff() * self.fixed() } else { self.fixed() * 1000.0 };
        int_price(price)
    }
}

/// Склад товаров здания (`Workshop::m_articles`): по номеру прототипа.
#[derive(Clone, Debug, Default)]
pub struct Shop {
    pub articles: BTreeMap<usize, Article>,
}

impl Shop {
    /// `AddArticle`: товар, который уже есть, не трогается.
    fn add(&mut self, game: &Game, a: Article) {
        if let Some(id) = game.prototype_id(&a.proto) {
            self.articles.entry(id).or_insert(a);
        }
    }

    pub fn article(&self, game: &Game, proto: &str) -> Option<&Article> {
        self.articles.get(&game.prototype_id(proto)?)
    }

    fn article_mut(&mut self, game: &Game, proto: &str) -> Option<&mut Article> {
        self.articles.get_mut(&game.prototype_id(proto)?)
    }

    pub fn amount(&self, game: &Game, proto: &str) -> u32 {
        self.article(game, proto).map_or(0, |a| a.amount)
    }
}

/// Какое здание торгует прототипом: `true` — магазин, `false` — мастерская.
pub fn sold_in_shop(game: &Game, proto: &str) -> Option<bool> {
    let class = game.prototype_attr(proto, "Class")?;
    if SHOP_CLASSES.contains(&class) {
        Some(true)
    } else if WORKSHOP_CLASSES.contains(&class) {
        Some(false)
    } else {
        None
    }
}

/// Цены всех товаров города (`help::GetWarePricesForTown`) по номеру прототипа: прототип, почём
/// город продаёт (`GetBuyPriceByPrototypeId`) и почём покупает (`GetSellPriceByPrototypeId`).
pub fn ware_prices(game: &Game, world: &World, shop: i32) -> std::collections::BTreeMap<usize, (String, i32, i32)> {
    let goods = goods(game, world);
    game.prototype_order()
        .iter()
        .enumerate()
        .filter(|(_, n)| goods.contains(n))
        .map(|(i, n)| (i, (n.clone(), town_sells_for(game, world, shop, n), town_buys_for(game, world, shop, n))))
        .collect()
}

/// Прототипы товаров (`GetPrototypeIdsByResourceId("GOODS")`) по номерам.
pub fn goods(game: &Game, world: &World) -> Vec<String> {
    game.prototype_order()
        .iter()
        .filter(|n| world.items.resource_of(n).is_some_and(|r| world.items.resources.kind_of(r, "goods")))
        .cloned()
        .collect()
}

/// `Town::_InitializeWorkshops`: товары прототипа города (их случайный множитель общий у всех
/// городов прототипа — он считается при загрузке прототипа), затем все `GOODS`.
/// Товары зданий и множители цены города из сейва (`Workshop::LoadRuntimeValues`,
/// `Town::LoadRuntimeValues` при `ShouldInitializeWorkshops="0"`): генерации нет, предметы прилавков
/// уже пришли из сцены.
pub fn restore_town(game: &Game, world: &mut World, saved: &Stock) {
    for (b, articles) in &saved.articles {
        let shop = world.shops.entry(*b).or_default();
        shop.articles.clear();
        for a in articles {
            shop.add(game, a.clone());
        }
        world.town_coeffs.insert(*b, saved.coeffs.clone());
    }
}

/// Сохранённое состояние торговли города: товары по зданиям и множители по типам ресурсов.
#[derive(Clone, Debug, Default)]
pub struct Stock {
    pub articles: Vec<(i32, Vec<Article>)>,
    pub coeffs: Vec<(String, f32)>,
}

pub fn init_town(game: &Game, world: &mut World, rand: &mut Rand, town_proto: &str, shop: Option<i32>, workshop: Option<i32>) {
    for b in [shop, workshop].into_iter().flatten() {
        world.shops.entry(b).or_default();
    }
    let key = town_proto.to_ascii_lowercase();
    if !world.town_articles.contains_key(&key) {
        let own: Vec<Article> = game
            .prototype(town_proto)
            .map(|p| p.children_named("Article").filter_map(|el| Article::from_xml(game, el)).collect())
            .unwrap_or_default();
        let own = own
            .into_iter()
            .map(|mut a| {
                a.finish(game, rand);
                a
            })
            .collect();
        world.town_articles.insert(key.clone(), own);
    }
    let building = |proto: &str| match sold_in_shop(game, proto) {
        Some(true) => shop,
        Some(false) => workshop,
        None => None,
    };
    for a in world.town_articles[&key].clone() {
        if let Some(b) = building(&a.proto) {
            world.shops.get_mut(&b).unwrap().add(game, a);
        }
    }
    for proto in goods(game, world) {
        if let Some(b) = building(&proto) {
            if world.shops[&b].article(game, &proto).is_none() {
                let a = Article::new(game, &proto, rand);
                world.shops.get_mut(&b).unwrap().add(game, a);
            }
        }
    }
    // Множители цены по типам ресурсов (`CreateResourceIdToCoeffMap`): `<ResourceCoeff>` самого
    // прототипа города, у каждого типа — случайный в пределах разброса, по возрастанию номеров.
    let mut wanted: BTreeMap<i32, (String, f32, f32)> = BTreeMap::new();
    for rc in game.prototype(town_proto).into_iter().flat_map(|p| p.children_named("ResourceCoeff")) {
        let res = rc.attr("Resource").unwrap_or("").to_ascii_lowercase();
        let id = world.items.resources.id(&res);
        if id < 0 {
            eprintln!("город {town_proto}: неизвестный тип ресурса «{res}»");
            continue;
        }
        wanted.insert(id, (res, rc.attr_f32("Coeff").unwrap_or(1.0), rc.attr_f32("Dispersion").unwrap_or(0.0)));
    }
    let coeffs: Vec<(String, f32)> = wanted
        .into_values()
        .map(|(res, coeff, disp)| {
            let d = disp * 0.009_999_999_8;
            let (lo, hi) = (1.0 - d, 1.0 + d);
            (res, (rand.next() as f32 * 0.000_030_518_509 * (hi - lo) + lo) * coeff)
        })
        .collect();
    // Склад орудий магазина и мастерской — генератором города, потом аффиксы на орудия и на
    // кабины с кузовами (`GenerateGunRepository`, `ApplyAffixGeneratorToRepository`).
    let attr = |k: &str| game.prototype_attr(town_proto, k).map(str::trim).filter(|v| !v.is_empty());
    let count = |k: &str| attr(k).and_then(|v| v.parse::<i32>().ok()).filter(|&v| v >= 0).unwrap_or(0) as u32;
    let known = |k: &str| attr(k).filter(|v| game.prototype(v).is_some()).map(str::to_string);
    let (gun_gen, gun_affix, cb_affix) = (known("GunGenerator"), known("GunAffixGenerator"), known("CabinsAndBasketsAffixGenerator"));
    for b in [shop, workshop].into_iter().flatten() {
        world.town_coeffs.insert(b, coeffs.clone());
        if let Some(g) = &gun_gen {
            if let Some(c) = world.counter(b, Counter::GunsAndGadgets) {
                generate_items(game, world, rand, g, count("DesiredGunsInWorkshop"), c);
            }
        }
        if let Some(g) = &gun_affix {
            affixes_on_counter(world, rand, b, Counter::GunsAndGadgets, g, count("GunAffixesCount"), "gun");
        }
        if let Some(g) = &cb_affix {
            affixes_on_counter(world, rand, b, Counter::CabinsAndBaskets, g, count("CabinsAndBasketsAffixesCount"), "vehicle_part");
        }
    }
}

/// Заполнить прилавок генератором (`RepositoryObjectsGenerator::Generate`): случайные прототипы
/// из списка, пока предметов меньше `count` или пока очередной не перестанет влезать.
fn generate_items(game: &Game, world: &mut World, rand: &mut Rand, generator: &str, count: u32, counter: i32) {
    let objects: Vec<String> = game.prototype(generator).into_iter().flat_map(|p| p.children_named("Object")).filter_map(|o| o.attr("PrototypeName")).filter(|n| !n.is_empty()).map(str::to_string).collect();
    if objects.is_empty() {
        return;
    }
    while world.repos.get(&counter).map_or(0, |r| r.items.len()) < count as usize {
        let i = (objects.len() as u32 * rand.next()) / 0x8000;
        if !world.repo_add_items(counter, &objects[i as usize], 1) {
            break;
        }
    }
}

/// Аффиксы генератором на каждый предмет прилавка с типом ресурса `resource` или его потомком.
#[allow(clippy::too_many_arguments)]
fn affixes_on_counter(world: &mut World, rand: &mut Rand, building: i32, counter: Counter, generator: &str, count: u32, resource: &str) {
    let Some(c) = world.counter(building, counter) else { return };
    let objs: Vec<i32> = world.repos[&c].items.iter().map(|it| it.obj).collect();
    for obj in objs {
        let fits = world.get(obj).and_then(|e| world.items.resource_of(&e.prototype)).is_some_and(|r| world.items.resources.kind_of(r, resource));
        if fits {
            crate::affix::generate(world, generator, obj, count, rand);
        }
    }
}

/// Множитель цены города для объекта (`Town::GetObjResourceCoeff`): первый тип по номерам, чей
/// потомок — тип объекта; иначе 1.
pub fn town_coeff(world: &World, building: i32, obj: i32) -> f32 {
    let Some(res) = world.get(obj).and_then(|e| world.items.resource_of(&e.prototype)) else { return 1.0 };
    world.town_coeffs.get(&building).and_then(|c| c.iter().find(|(r, _)| world.items.resources.kind_of(res, r))).map_or(1.0, |c| c.1)
}

/// Цена объекта с множителем (`Obj::GetPrice` и переопределения): товар — цена прототипа × доля
/// прочности; часть машины — её цена (с аффиксами) × доля прочности (без прочности — 0); орудие
/// с ограниченным запасом — ещё и снаряды в обойме и запасе; остальное (гаджеты) — цена прототипа.
pub fn object_price(game: &Game, world: &World, obj: i32, coeff: f32) -> i32 {
    let Some(e) = world.get(obj) else { return 0 };
    let class = e.class.as_str();
    let dur = |none: f32| match e.health {
        Some((cur, max)) if max >= 0.001 => cur / max,
        Some(_) => 0.0,
        None => none,
    };
    let base = price_of(game, &e.prototype) as f32;
    if class == "Ware" {
        return int_price((base as f64 * (coeff * dur(1.0)) as f64) as f32);
    }
    let gun = crate::affix::GUN_CLASSES.contains(&class);
    if !gun && !matches!(class, "CompoundGun" | "Cabin" | "Basket" | "Chassis" | "Wheel" | "VehiclePart") {
        return int_price(base * coeff);
    }
    let own = crate::affix::get(world, obj, crate::affix::PRICE);
    let mut price = int_price(coeff * dur(0.0) * own);
    // Составное орудие — своя цена и снаряды первой половинки (`CompoundGun::GetPrice`, `_GetFirstGun`).
    let first = world.items.compound_parts(&e.prototype).first().map(|(_, p)| p.as_str());
    if let Some(proto) = if gun { Some(e.prototype.as_str()) } else { first } {
        let flag = |k: &str| !matches!(game.prototype_attr(proto, k).map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("false" | "0"));
        let (pool_size, limited) = crate::affix::shells_pool(game, proto);
        let shell = game.prototype_attr(proto, "BulletPrototype").filter(|s| game.prototype(s).is_some());
        if let (true, true, Some(shell)) = (flag("WithCharging"), limited, shell) {
            let charge = game.prototype_f32(proto, "ChargeSize").unwrap_or(20.0).max(0.0) as u32;
            let (pool, cur) = world.props.get(&obj).and_then(|p| p.shells).unwrap_or((pool_size, charge));
            price += ((((pool + cur) * price_of(game, shell) as u32) as f64) * coeff as f64) as i32;
        }
    }
    price
}

/// Почём город продаёт предмет (`Workshop::GetObjectSellPrice`): товар списка — по цене товара,
/// прочее — по своей цене с множителем города.
pub fn object_sell_price(game: &Game, world: &World, building: i32, obj: i32) -> i32 {
    let Some(e) = world.get(obj) else { return -1 };
    let Some(s) = world.shops.get(&building) else { return -3 };
    match s.article(game, &e.prototype) {
        Some(a) => a.sell_price(),
        None => own_price(game, world, building, obj),
    }
}

/// Своя цена объекта в городе (`Obj::GetPrice` с множителем города на каждый объект): у машины —
/// сумма её частей и груза кузова (`Vehicle::GetPrice`, `ComplexPhysicObj::GetPrice`: сама машина
/// ничего не стоит), у прочего — `object_price`.
pub fn own_price(game: &Game, world: &World, building: i32, obj: i32) -> i32 {
    let one = |o: i32| object_price(game, world, o, town_coeff(world, building, o));
    if world.get(obj).is_some_and(|e| e.class == "Vehicle") {
        let parts: i32 = world.parts_of(obj).values().map(|&o| one(o)).sum();
        let cargo: i32 = world.repos.get(&obj).map_or(0, |r| r.items.iter().map(|it| one(it.obj)).sum());
        return parts + cargo;
    }
    one(obj)
}

/// Почём город продаёт прототип (`GetBuyPriceByPrototypeId`): `NOT_SELLED`, если не вывозит.
pub fn town_sells_for(game: &Game, world: &World, shop: i32, proto: &str) -> i32 {
    match world.shops.get(&shop).and_then(|s| s.article(game, proto)) {
        Some(a) if a.sellable => a.sell_price(),
        _ => NOT_SELLED,
    }
}

/// Сколько город платит за прототип (`GetSellPriceByPrototypeId`): без магазина — `NOT_BUYED`.
pub fn town_buys_for(game: &Game, world: &World, shop: i32, proto: &str) -> i32 {
    let Some(s) = world.shops.get(&shop) else { return NOT_BUYED };
    match s.article(game, proto) {
        Some(a) => a.buy_price(),
        None => price_of(game, proto),
    }
}

/// Цена предмета без товара в списке (`Obj::GetPrice`): цена прототипа.
fn price_of(game: &Game, proto: &str) -> i32 {
    game.prototype_f32(proto, "Price").unwrap_or(0.0).max(0.0) as i32
}

/// Сколько город даст за этот предмет (`Workshop::GetObjectBuyPrice`): цена товара на долю
/// прочности; не товар списка — половина цены (`cp_sellPriceCoeff`).
pub fn object_buy_price(game: &Game, world: &World, shop: i32, obj: i32) -> i32 {
    let Some(e) = world.get(obj) else { return -1 };
    let Some(s) = world.shops.get(&shop) else { return NOT_BUYED };
    let price = match s.article(game, &e.prototype) {
        Some(a) => {
            let coeff = match e.health {
                Some((cur, max)) if max >= 0.001 => cur / max,
                Some(_) => 0.0,
                None => 1.0,
            };
            coeff * a.buy_price() as f32
        }
        None => own_price(game, world, shop, obj) as f32 * game.config_f32("cp_sellPriceCoeff", 0.5),
    };
    int_price(price)
}

/// Берёт ли прилавок орудий предмет (`SaleWnd::GetResourceIdsForTabItem`: `GUN` и `GADGET`).
pub fn fits_gun_counter(world: &World, obj: i32) -> bool {
    world.get(obj).and_then(|e| world.items.resource_of(&e.prototype)).is_some_and(|r| world.items.resources.kind_of(r, "gun") || world.items.resources.kind_of(r, "gadget"))
}

/// Игрок покупает предмет с прилавка (`RepositoryWnd::GiveUpItem` прилавка, затем `AddItem`
/// кузова): цена — `GetBuyPriceByObjId`; денег не хватает — «NotEnoughGold». Место в кузове —
/// клетка `origin` или первое свободное.
pub fn buy_from_counter(game: &Game, world: &mut World, who: i32, building: i32, counter: i32, obj: i32, vehicle: i32, origin: Option<(i32, i32)>) -> Result<(), Refusal> {
    let price = can_buy_from_counter(game, world, who, building, counter, obj, vehicle, origin)?;
    world.spend(who, price as i64);
    match origin {
        Some(o) => {
            world.move_item(counter, obj, vehicle, o);
        }
        None => {
            world.repo_take(counter, obj);
            world.repo_add_object(vehicle, obj);
        }
    }
    Ok(())
}

/// Проверки `buy_from_counter` без покупки: цена, если купить можно (сеть: гость спрашивает хоста только о том, что
/// купил бы).
pub fn can_buy_from_counter(game: &Game, world: &World, who: i32, building: i32, counter: i32, obj: i32, vehicle: i32, origin: Option<(i32, i32)>) -> Result<i32, Refusal> {
    let Some(item) = world.repos.get(&counter).and_then(|r| r.items.iter().find(|it| it.obj == obj)).copied() else { return Err("") };
    let fits = world.repos.get(&vehicle).is_some_and(|r| match origin {
        Some(o) => r.fits(item.size, o, None),
        None => r.can_place(item.size, 1),
    });
    if !fits {
        return Err("NotEnoughSpace");
    }
    let price = object_sell_price(game, world, building, obj);
    if price < 0 {
        return Err("");
    }
    if world.get(who).is_none() {
        return Err("");
    }
    if (price as i64) > world.money_of(who) {
        return Err("NotEnoughGold");
    }
    Ok(price)
}

/// Игрок продаёт предмет кузова на прилавок (`GiveUpItem` кузова к прилавку, `AddItem`
/// прилавка): деньги — `GetSellPriceByObjId`, предмет ложится на первое свободное место (прилавок
/// сам сортируется), чинится и заряжается (`help::RepairObj`).
pub fn sell_to_counter(game: &Game, world: &mut World, who: i32, building: i32, counter: i32, vehicle: i32, obj: i32) -> bool {
    if !fits_gun_counter(world, obj) {
        return false;
    }
    let Some(item) = world.repo_item(obj) else { return false };
    if !world.repos.get(&counter).is_some_and(|r| r.can_place(item.size, 1)) {
        return false;
    }
    let price = object_buy_price(game, world, building, obj);
    if !world.repo_take(vehicle, obj) {
        return false;
    }
    if price >= 0 {
        world.add_money(who, price as i64);
    }
    world.repo_add_object(counter, obj);
    repair(world, obj);
    true
}

/// `help::RepairObj` части машины: прочность — наибольшая, у орудия — полная обойма и запас.
pub fn repair(world: &mut World, obj: i32) {
    if let Some(e) = world.get_mut(obj) {
        if let Some((_, max)) = e.health {
            e.health = Some((max, max));
        }
    }
    if let Some(p) = world.props.get_mut(&obj) {
        p.shells = None;
        // `SetChargeState(csReady)`.
        p.charging = None;
    }
}

/// Подходит ли предмет машине (`help::IsChildObjCompatibleWithVehicle`): у части есть гнездо её
/// типа, куда её можно поставить сейчас; у гаджета — место в кабине (`GetMaxGadgets`).
pub fn fits_vehicle(game: &Game, world: &World, obj: i32, vehicle: &str, parts: &std::collections::HashMap<String, String>) -> bool {
    let Some(e) = world.get(obj) else { return false };
    let Some(res) = world.items.resource_of(&e.prototype) else { return false };
    let r = &world.items.resources;
    if e.class == "Gadget" {
        let Some(cabin) = parts.values().find(|p| game.prototype_attr(p, "Class") == Some("Cabin")) else { return false };
        // Места гаджетов кабины — по имени типа (`std::map`), без `MaxAmount` — как у прошлого.
        let mut slots: BTreeMap<String, i32> = BTreeMap::new();
        let mut amount = -1;
        if let Some(d) = game.prototype_chain(cabin).into_iter().find_map(|p| p.child("GadgetDescription")) {
            for s in d.children_named("Slot") {
                if let Some(a) = s.attr("MaxAmount").and_then(|v| v.trim().parse().ok()) {
                    amount = a;
                }
                slots.entry(s.attr("ResourceType").unwrap_or("").to_string()).or_insert(amount);
            }
        }
        return slots.iter().find(|(t, _)| r.kind_of(res, t)).is_some_and(|(_, &n)| n > 0);
    }
    let gun = crate::affix::GUN_CLASSES.contains(&e.class.as_str());
    if !gun && !matches!(e.class.as_str(), "CompoundGun" | "Cabin" | "Basket" | "Chassis" | "Wheel" | "VehiclePart") {
        return false;
    }
    let slots = crate::generator::slots(game, vehicle);
    slots.iter().any(|s| crate::generator::can_attach(game, &slots, parts, &s.id) && r.kind_of(res, &s.resource))
}

/// Почему покупка не вышла — имя строки сообщения.
pub type Refusal = &'static str;

/// Игрок покупает штуку товара (`WareList::SellWare`): город должен его вывозить и иметь, денег
/// должно хватить, в кузове — найтись место.
/// `Ok` — новый предмет в кузове.
pub fn sell_to_player(game: &Game, world: &mut World, who: i32, shop: i32, proto: &str, vehicle: i32) -> Result<i32, Refusal> {
    let price = town_sells_for(game, world, shop, proto);
    if price == NOT_SELLED {
        return Err("WareNotSelledByTown");
    }
    if price < 0 {
        return Err("");
    }
    if world.shops.get(&shop).map_or(0, |s| s.amount(game, proto)) == 0 {
        return Err("NoWare");
    }
    if world.get(who).is_none() {
        return Err("");
    }
    if price as i64 > world.money_of(who) {
        return Err("NotEnoughGold");
    }
    let obj = world.create(proto);
    if !world.repo_add_object(vehicle, obj) {
        world.remove(obj);
        return Err("NotEnoughSpace");
    }
    world.spend(who, price as i64);
    if let Some(a) = world.shops.get_mut(&shop).and_then(|s| s.article_mut(game, proto)) {
        a.amount -= 1;
    }
    // `Workshop::SellArticle`: торговля игрока — в статистику.
    let level = world.level_name.clone();
    world.stats.add_int(crate::stats::WARES, &level, 1);
    Ok(obj)
}

/// Проверки `sell_to_player` без покупки (сеть: гость спрашивает хоста только о том, что купил бы); место в кузове —
/// по размеру прототипа.
pub fn can_sell_to_player(game: &Game, world: &World, who: i32, shop: i32, proto: &str, vehicle: i32) -> Result<(), Refusal> {
    let price = town_sells_for(game, world, shop, proto);
    if price == NOT_SELLED {
        return Err("WareNotSelledByTown");
    }
    if price < 0 {
        return Err("");
    }
    if world.shops.get(&shop).map_or(0, |s| s.amount(game, proto)) == 0 {
        return Err("NoWare");
    }
    if world.get(who).is_none() {
        return Err("");
    }
    if price as i64 > world.money_of(who) {
        return Err("NotEnoughGold");
    }
    if !world.repos.get(&vehicle).is_some_and(|r| r.can_place(world.items.size_of(proto), 1)) {
        return Err("NotEnoughSpace");
    }
    Ok(())
}

/// Можно ли продать предмет в окно товаров (`WareWnd::IsItemCompatibleByResourceType`): только
/// `GOODS`.
pub fn is_goods(world: &World, obj: i32) -> bool {
    world.get(obj).and_then(|e| world.items.resource_of(&e.prototype)).is_some_and(|r| world.items.resources.kind_of(r, "goods"))
}

/// Игрок продаёт предмет из кузова: сначала деньги по текущей цене (`RepositoryWnd::GiveUpItem`),
/// затем товар ложится на склад города (`Workshop::BuyArticle`), а предмет пропадает.
pub fn buy_from_player(game: &Game, world: &mut World, rand: &mut Rand, who: i32, shop: i32, vehicle: i32, obj: i32) -> bool {
    if !is_goods(world, obj) || !world.shops.contains_key(&shop) {
        return false;
    }
    let price = object_buy_price(game, world, shop, obj);
    if !world.repo_take(vehicle, obj) {
        return false;
    }
    if price >= 0 {
        world.add_money(who, price as i64);
    }
    buy_article(game, world, rand, shop, obj);
    world.remove(obj);
    true
}

/// Товар — на склад города (`Workshop::BuyArticle`): нет его в списке — город заводит (`AddArticle`), и единицей
/// больше. Не товар (класс не `Ware`) — ничего. Сам предмет убирает вызывающий.
pub fn buy_article(game: &Game, world: &mut World, rand: &mut Rand, shop: i32, obj: i32) {
    let proto = world.get(obj).map(|e| e.prototype.clone()).unwrap_or_default();
    if game.prototype_attr(&proto, "Class") != Some("Ware") || !world.shops.contains_key(&shop) {
        return;
    }
    if world.shops[&shop].article(game, &proto).is_none() {
        let a = Article::new(game, &proto, rand);
        world.shops.get_mut(&shop).unwrap().add(game, a);
    }
    if let Some(a) = world.shops.get_mut(&shop).and_then(|s| s.article_mut(game, &proto)) {
        a.amount += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn article(min: i32, max: i32, amount: u32) -> Article {
        Article {
            proto: "potato".into(),
            base_price: 100,
            dispersion: 0.0,
            external: 1.0,
            random: 1.0,
            runtime: 1.0,
            sellable: true,
            buyable: true,
            amount,
            min,
            max,
            saturation: true,
            demand: true,
            period: 60.0,
            since: 0.0,
        }
    }

    /// Спрос: пустой склад — 5/3 цены, полный — 1/3; не ввозимое город берёт за треть.
    #[test]
    fn demand_prices() {
        assert_eq!(article(0, 60, 0).sell_price(), 167);
        assert_eq!(article(0, 60, 60).sell_price(), 33);
        assert_eq!(article(0, 60, 30).buy_price(), 100);
        let mut a = article(0, 60, 30);
        a.buyable = false;
        assert_eq!(a.buy_price(), 33);
        a.sellable = false;
        assert_eq!(a.sell_price(), 100_000);
        // Товара меньше нижнего предела: множитель 0, цена — 1.
        assert_eq!(article(5, 60, 2).sell_price(), 1);
    }

    /// Южный (`TheTown`) на `r1m1`: дрова вывозит, картошку ввозит; товары — по номерам
    /// прототипов, картошка первой.
    #[test]
    fn south_town_shop() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let mut world = World::load(&game, &dir, "r1m1", 4096.0);
        let towns = crate::towns::load(&game, &dir, &mut world, &mut Rand::new(1));
        let south = towns.iter().find(|t| t.name == "TheTown").expect("Южный");
        let shop = south.shop.expect("магазин");
        let goods = goods(&game, &world);
        for g in &goods {
            println!("{g}: продаёт {} покупает {} есть {}", town_sells_for(&game, &world, shop, g), town_buys_for(&game, &world, shop, g), world.shops[&shop].amount(&game, g));
        }
        assert_eq!(goods.first().map(String::as_str), Some("potato"));
        let wood = world.shops[&shop].article(&game, "firewood").expect("дрова");
        assert!(wood.sellable && !wood.buyable);
        assert!(town_sells_for(&game, &world, shop, "firewood") > 0);
        assert_eq!(town_sells_for(&game, &world, shop, "potato"), NOT_SELLED);
        assert!(town_buys_for(&game, &world, shop, "potato") > 0);
    }

    /// Гнездо спецоружия без `lpName` требует у кузова точку `NO_LP`: на Жуке с `bugCargo01` мины
    /// не встают (значок «не подходит»), с `bugCargo02` — встают; на Круизёре гнезда нет вовсе.
    #[test]
    fn special_weapon_needs_basket_no_lp() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let mut world = World::load(&game, &dir, "r1m1", 4096.0);
        let mine = world.create("minePusher");
        let gun = world.create("hornet01");
        let mut parts = crate::generator::default_parts(&game, "r1m1_bug01");
        assert_eq!(parts.get("BASKET").map(String::as_str), Some("bugCargo01"));
        assert!(!fits_vehicle(&game, &world, mine, "r1m1_bug01", &parts));
        assert!(fits_vehicle(&game, &world, gun, "r1m1_bug01", &parts));
        parts.insert("BASKET".into(), "bugCargo02".into());
        assert!(fits_vehicle(&game, &world, mine, "r1m1_bug01", &parts));
        let cruiser = crate::generator::default_parts(&game, "Cruiser01");
        assert!(!fits_vehicle(&game, &world, mine, "Cruiser01", &cruiser));
    }

    /// Прилавок орудий Южного: три гаджета из сцены, орудия генератора `gunTownSouthGenerator` до
    /// 15 предметов, гаджеты — после орудий (сортировка по типу ресурса); на части орудий —
    /// аффиксы `townaffixGenerator`, и цена у них своя.
    #[test]
    fn south_town_guns() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let mut world = World::load(&game, &dir, "r1m1", 4096.0);
        let towns = crate::towns::load(&game, &dir, &mut world, &mut Rand::new(1));
        let south = towns.iter().find(|t| t.name == "TheTown").expect("Южный");
        let shop = south.shop.expect("магазин");
        let counter = world.counter(shop, Counter::GunsAndGadgets).expect("прилавок орудий");
        let items = world.repos[&counter].items.clone();
        assert!(items.len() >= 15, "предметов {}", items.len());
        let mut with_affixes = 0;
        for it in &items {
            let e = world.get(it.obj).unwrap();
            let names = crate::affix::names(&world, it.obj);
            with_affixes += usize::from(!names.is_empty());
            println!(
                "{:>2},{:<2} {} [{}] цена {} (прототип {}), продаёт {}, купит {}",
                it.origin.0,
                it.origin.1,
                e.prototype,
                names.join(" "),
                crate::affix::get(&world, it.obj, crate::affix::PRICE),
                price_of(&game, &e.prototype),
                object_sell_price(&game, &world, shop, it.obj),
                object_buy_price(&game, &world, shop, it.obj)
            );
        }
        // Типы ресурсов идут по возрастанию номеров: каждый следующий — ниже всех прежних.
        let ranks: Vec<i32> = items.iter().map(|it| it.res).collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "порядок {ranks:?}");
        assert!(items.iter().any(|it| world.get(it.obj).unwrap().class == "Gadget"));
        assert!(with_affixes > 0, "ни одного аффикса");
    }

    /// Покупка и продажа вторым игроком (объект `Player` с деньгами) трогают его кошелёк, а не хоста.
    #[test]
    fn second_player_pays() {
        let root = Game::locate(None).expect("папка игры");
        let game = Game::open(root).expect("игра");
        let dir = game.root.join("data/maps/r1m1");
        let mut world = World::load(&game, &dir, "r1m1", 4096.0);
        let towns = crate::towns::load(&game, &dir, &mut world, &mut Rand::new(1));
        let shop = towns.iter().find(|t| t.name == "TheTown").and_then(|t| t.shop).expect("магазин Южного");
        let host = world.player.unwrap();
        world.get_mut(host).unwrap().money = 1000;
        let guest = world.add_test_player(1000);
        let vehicle = world.player_vehicle_of(guest).unwrap();
        let price = town_sells_for(&game, &world, shop, "firewood") as i64;
        assert!(price > 0);
        // Дрова из магазина: деньги списываются у гостя.
        let ground = world.items.ground_size;
        world.repos.entry(vehicle).or_insert_with(|| crate::repository::Repository::plain(ground));
        sell_to_player(&game, &mut world, guest, shop, "firewood", vehicle).expect("купить дрова");
        assert_eq!(world.get(guest).unwrap().money, 1000 - price);
        assert_eq!(world.get(host).unwrap().money, 1000);
        // Без денег гостя отказ, хост при этом богат.
        world.get_mut(guest).unwrap().money = 0;
        assert_eq!(sell_to_player(&game, &mut world, guest, shop, "firewood", vehicle), Err("NotEnoughGold"));
        assert_eq!(world.get(host).unwrap().money, 1000);
        // Продажа предмета кузова — деньги гостю.
        world.get_mut(guest).unwrap().money = 0;
        let potato = world.create("potato");
        assert!(world.repo_add_object(vehicle, potato));
        let mut rand = Rand::new(1);
        let earn = object_buy_price(&game, &world, shop, potato) as i64;
        assert!(buy_from_player(&game, &mut world, &mut rand, guest, shop, vehicle, potato));
        assert_eq!(world.get(guest).unwrap().money, earn);
        assert_eq!(world.get(host).unwrap().money, 1000);
    }
}
