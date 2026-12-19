<p align="center">
  <img src="docs/exmachina_rust.png" alt="Ex Machina on Rust" width="760">
</p>

## Описание

**Ex Machina on Rust** — полная замена оригинального exe на языке Rust, совместимая с оригинальной игрой, Community Remaster/Patch и модификациями.

В данный момент реализована практически полная совместимость с ресурсами Ex Machina Community Remaster.

Ознакомиться с последними версиями: [Releases](https://github.com/Gnome627/exm-rust/releases).

### Буду рад видеть Вашу обратную связь по багам и игровому опыту в Issues! В случае обнаружения несовместимости и багов в связке с оригинальной игрой, ComRem и любыми модификациями, пожалуйста, также пишите в ишью. ###

## Основные изменения и нововведения

**Движок**
- Рендер: DirectX → [wgpu](https://wgpu.rs)
- Физика: ODE → [Rapier](https://rapier.rs)

**Графика**
- Тени от ландшафта, объектов и облаков
- Солнце (оно есть)
- Сумеречные лучи, объёмный туман, Ground Ambient
- Волюметрик облака
- Трассировка отражений (+ для не-RTX карт Динамические отражения или SSR)
- Улучшенные источники света с динамическим затенением от объектов
- Пер(е)делка воды
- Лужи во время дождя
- Ночью города видно издалека (если точнее, то зарево над ними)
- Ветер колышет траву и сдувает пыль из-под колёс
- Настройка качества травы и теней
- Ограничитель кадров

**Игра**
- Динамическая смена времени суток с возможностью включить полный непрерывный цикл 24 часа (без изменения базовой игровой логики, опционально)
- Динамическая смена погоды
- Деформация мешей автомобилей (опционально)
- Настройка FOV
- Звук переключения передач (опционально)
- Влияние прочности на характеристики оружия
- Правки системы гаджетов
- Караваны стараются ездить по дорогам, держаться кучей и разъезжаться со встречными (ключевое слово «стараются»)
- Список товаров в городе на карте теперь можно прокрутить колёсиком (привет модам)
- При запуске сразу попадаем в главное меню. Вступление по-прежнему можно посмотреть оттуда
- И всякие мелочи, которые я сходу не назову

<img width="2560" height="1440" alt="image" src="https://github.com/user-attachments/assets/fdba0250-5806-4d74-b226-e2cb79477af1" />
<img width="2560" height="1440" alt="image" src="https://github.com/user-attachments/assets/a5270819-acf8-41f2-9ef6-b57e5d678203" />
<img width="2560" height="1440" alt="image" src="https://github.com/user-attachments/assets/ae710394-b42c-44ce-8684-112a70e68f9c" />

Так как модификация не предполагает изменения файлов игры, новые строковые значения вынесены отдельно и сохраняются в `exm-rust_strings.xml` при первом запуске.
English variant with every release: download `exm-rust_strings_en.xml` and save it like `exm-rust_strings.xml` next to exm-rust.exe in the game folder root.

## Рекомендуемые системные требования

**CPU**: Intel Core I5 2400 или аналогичные AMD и лучше

**GPU**: NVIDIA GeForce GTX 750 2GB и лучше, NVIDIA RTX/AMD RX 6000+ для поддержки трассировки отражений

**RAM**: 2GB DDR4

Рекомендуется ставить игру на SSD

## Авторы

- **Дмитрий Сащенко** ([Gnome627](https://github.com/Gnome627)) — главный вайбкодер
- **Tex** ([TheTexTF](https://github.com/TheTexTF)) — невероятно огромная помощь в тестировании и отлове багов.
- **ICAS-14** ([ICAS-14](https://github.com/ICAS-14)) — large spasibki за помощь в тестировании.
- **Maxim Alexandrovich** ([la4zen](https://github.com/la4zen)) — просто big thanks, крутой мужик.
- **Mindflower** ([mindflower](https://github.com/mindflower)) — огромная благодарность за воссозданный с нуля движок Ex Machina на C++, используемый в exm-rust как справочник для сверки с логикой оригинала. ([retruxx](https://github.com/mindflower/retruxx))
- **DEMTeam** ([DeusExMachinaTeam](https://github.com/DeusExMachinaTeam)), а именно **Seel**, **ThePlain**, **nebrosarth**, **__nEmPoBu4__**, **Павлик RPG** и всем-всем-всем — большая любовь за Community Remaster.

Авторами оригинальной игры являются Targem Games и Buka Entertainment. Данные игры в репозиторий не входят. Для запуска необходима лицензионная копия.

## Используемые ИИ-агенты и инструменты

- **Claude Code** Opus 5.5
- **Codex** GPT-6.1 Sol/GPT-6 Astra
- **Kimi** K3.1 Pro
- **emagent** — собственный MCP-сервер, упрощает чтение данных игры и поиск по коду exm-rust

Правила для агентов — [CLAUDE.md](CLAUDE.md), устройство движка и команды проверок —
[AGENT_NOTES.md](AGENT_NOTES.md), доска задач — [TASKS.md](TASKS.md).
