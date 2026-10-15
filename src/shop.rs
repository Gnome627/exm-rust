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
use crate::world::World;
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
        None => price_of(game, &e.prototype) as f32 * game.config_f32("cp_sellPriceCoeff", 0.5),
    };
    int_price(price)
}

/// Почему покупка не вышла — имя строки сообщения.
pub type Refusal = &'static str;

/// Игрок покупает штуку товара (`WareList::SellWare`): город должен его вывозить и иметь, денег
/// должно хватить, в кузове — найтись место.
pub fn sell_to_player(game: &Game, world: &mut World, shop: i32, proto: &str, vehicle: i32) -> Result<(), Refusal> {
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
    let Some(player) = world.player else { return Err("") };
    if price as i64 > world.get(player).map_or(0, |e| e.money) {
        return Err("NotEnoughGold");
    }
    let obj = world.create(proto);
    if !world.repo_add_object(vehicle, obj) {
        world.remove(obj);
        return Err("NotEnoughSpace");
    }
    if let Some(p) = world.get_mut(player) {
        p.money -= price as i64;
    }
    if let Some(a) = world.shops.get_mut(&shop).and_then(|s| s.article_mut(game, proto)) {
        a.amount -= 1;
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
pub fn buy_from_player(game: &Game, world: &mut World, rand: &mut Rand, shop: i32, vehicle: i32, obj: i32) -> bool {
    if !is_goods(world, obj) || !world.shops.contains_key(&shop) {
        return false;
    }
    let price = object_buy_price(game, world, shop, obj);
    if !world.repo_take(vehicle, obj) {
        return false;
    }
    if price >= 0 {
        if let Some(p) = world.player.and_then(|p| world.get_mut(p)) {
            p.money += price as i64;
        }
    }
    let proto = world.get(obj).map(|e| e.prototype.clone()).unwrap_or_default();
    if game.prototype_attr(&proto, "Class") == Some("Ware") {
        if world.shops[&shop].article(game, &proto).is_none() {
            // Товара нет в списке — город заводит его (`AddArticle`).
            let a = Article::new(game, &proto, rand);
            world.shops.get_mut(&shop).unwrap().add(game, a);
        }
        if let Some(a) = world.shops.get_mut(&shop).and_then(|s| s.article_mut(game, &proto)) {
            a.amount += 1;
        }
    }
    world.remove(obj);
    true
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
}
