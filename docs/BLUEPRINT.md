# runlab – blueprint

Návrh architektury: co je **jádro** (musí být vždy a funguje samo) a co jsou **moduly**
(dají se přidat a odebrat, aniž by se jádro nebo jiné moduly rozbily).

## 1. Principy

1. **Jádro funguje bez jediného modulu.** Bez zdrojů dat je to prázdná, ale použitelná aplikace:
   ruční zápis tréninku a plánu, přehled, kalendář.
2. **Jádro nezná žádný modul.** Moduly závisí na jádru, nikdy obráceně. Moduly nezávisí na sobě.
3. **Moduly spolu nemluví přímo.** Komunikují jen přes kanonická data (tabulky jádra) a události.
   Modul, který „potřebuje“ jiný, místo toho potřebuje *data* nebo *schopnost* a bez nich se zjednoduší.
4. **Data patří jádru, ne modulu.** Modul zapisuje do kanonických tabulek se svým `source`.
   Odebrání modulu data nesmaže; zůstanou jen pro čtení (smazání je samostatná, výslovná akce).
5. **Zdroj je vyměnitelný.** Garmin přes Python most, oficiální Garmin API, import FIT souboru:
   všechny plní stejné tabulky. Analýza a zobrazení nevědí, odkud data jsou.
6. **Vypnutí modulu je konfigurace, ne zásah do kódu.** Vypnutý modul nemá joby, routy, menu ani widgety.

## 2. Vrstvy

```
┌──────────────────────────── moduly (volitelné) ─────────────────────────────┐
│ zdroje            cíle               převodníky        pohledy               │
│ garmin-bridge     garmin-bridge      plan-parser       race-prep             │
│ sheet             notion-mirror      plan-ai           progress, readiness   │
│ fit-import        …                  …                 costs, activity-map   │
│ garmin-official                                                              │
└───────────────▲──────────────────────────▲────────────────────▲─────────────┘
                │ capability traity        │ události           │ routy, widgety
┌───────────────┴──────────────────────────┴────────────────────┴─────────────┐
│ JÁDRO                                                                       │
│ doménový model · úložiště (Parquet) · registr modulů · plánovač jobů ·      │
│ události · nastavení a tajné hodnoty · web shell · ingest API · ruční zápis │
│ základní pohledy: přehled, aktivity, kalendář plánu, nastavení modulů       │
└─────────────────────────────────────────────────────────────────────────────┘
```

## 3. Jádro (vždy přítomné)

| Část | Odpovědnost |
|---|---|
| **Doménový model** | kanonické typy a schémata tabulek (kap. 5). Jediná „pravda“ o tom, jak data vypadají. |
| **Úložiště** | Parquet, jeden soubor na tabulku (velké časové řady po souborech), atomický zápis, upsert podle klíče, verze schématu a migrace. |
| **Registr modulů** | načte moduly, zjistí jejich manifest, podle nastavení je zapne nebo vypne, hlídá jejich stav a chyby. |
| **Plánovač jobů** | spouští periodické úlohy modulů (sync), drží zámky, ukládá historii běhů (`job_runs`). Ruční spuštění z webu. |
| **Události** | interní sběrnice: `ActivityImported`, `HealthUpdated`, `PlanChanged`, `WorkoutStatusChanged`, … Moduly reagují, jádro jen doručuje. |
| **Nastavení a tajné hodnoty** | konfigurace jádra a modulů (soubor + env). Tajné hodnoty jen z env / souborů ve svazku, nikdy v Parquet ani v gitu. |
| **Web shell** | layout, navigace složená z registrovaných modulů, dashboard ze widgetů modulů, stránka *Moduly* (zapnout/vypnout, stav, poslední běh, chyby). |
| **Ingest API** | `POST /api/ingest/{tabulka}` pro kanonické záznamy s tokenem. Externí nástroje (n8n, skripty) tak můžou plnit data bez vlastního Rust modulu. |
| **Ruční zápis** | přidat/upravit aktivitu, položku plánu, závod. Díky tomu má jádro smysl i bez zdrojů. |
| **Základní pohledy** | přehled (objem po týdnech a měsících), seznam a detail aktivity (z kanonických dat), kalendář plánu vs. skutečnost. |

Co v jádru **není**: nic specifického pro Garmin, Google, Notion, OpenAI, trenérčinu tabulku ani žádnou
pokročilou analytiku.

## 4. Moduly

### 4.1 Schopnosti (capabilities)

Modul implementuje jednu nebo víc schopností. Jádro pracuje se schopnostmi, ne s konkrétními moduly.

| Schopnost | Co dělá | Příklad |
|---|---|---|
| `ActivitySource` | dodává aktivity (souhrn, kola, časové řady) | garmin-bridge, garmin-official, fit-import |
| `HealthSource` | denní zdraví (HRV, klidový tep, spánek, body battery, připravenost) | garmin-bridge |
| `PlanSource` | položky plánu, závody, blokace v kalendáři, profil (tempa, cíle), náklady | sheet |
| `WorkoutTarget` | zapíše strukturovaný trénink do hodinek / kalendáře zařízení a vrátí jeho stav | garmin-bridge |
| `PlanTransformer` | text plánu → strukturovaný trénink | plan-parser, plan-ai |
| `Mirror` | jednosměrná kopie dat jinam | notion-mirror |
| `View` | stránky, widgety na dashboard, položky menu | race-prep, progress, costs |

Když schopnost chybí, jádro se zachová rozumně: bez `WorkoutTarget` není tlačítko „Poslat do hodinek“,
bez `PlanTransformer` zůstane plán jako text, bez `HealthSource` se nezobrazí karta zdraví.

### 4.2 Manifest modulu

Každý modul popíše sám sebe; jádro z toho sestaví menu, nastavení a joby.

```
id:            garmin-bridge
name:          Garmin (neoficiální, Python most)
version:       1
capabilities:  [ActivitySource, HealthSource, WorkoutTarget]
config:        GARMIN_URL (výchozí http://garmin-connect:8000), GARMIN_API_KEY (tajné)
writes:        activities, activity_laps, activity_streams, health_daily, workout_status
jobs:          sync-activities (30 min), sync-health (6 h)
routes:        /m/garmin-bridge/…   (vlastní stránky, volitelné)
widgets:       stav připojení na dashboard
depends_on:    externí služba garmin-connect (ne jiný modul)
```

### 4.3 Životní cyklus

`nenainstalovaný` → `vypnutý` → `zapnutý` (→ `chyba`, zobrazí se na stránce Moduly).
Zapnutí: ověří konfiguraci a připojení, zaregistruje joby, routy a widgety.
Vypnutí: zastaví joby, skryje routy a widgety, data ponechá.
Odebrání: navíc nabídne smazání dat se `source = <modul>` (výslovné potvrzení).

## 5. Kanonická data (vlastní je jádro)

Každý záznam má `source` (id modulu nebo `manual`) a `external_id` (id u zdroje).
Klíč je `id = "{source}:{external_id}"`, takže dva zdroje se nepřepisují. Pokud dva zdroje dodají tutéž
aktivitu (Garmin neoficiální i oficiální), jádro je spáruje podle času začátku a délky a zobrazí jednu
(pořadí důvěry zdrojů je v nastavení).

| Tabulka | Klíč | Obsah |
|---|---|---|
| `activities` | id | začátek, typ, vzdálenost, čas, tep, převýšení, kcal, tempo, tréninkový efekt, název |
| `activity_laps` | id + pořadí | kola / mezičasy |
| `activity_streams/{id}.parquet` | čas | časová řada: tep, tempo, výška, kadence, GPS |
| `health_daily` | datum + source | HRV, klidový tep, spánek, skóre spánku, připravenost, body battery |
| `plan_entries` | id | datum, text plánu, stav (naplánováno / upraveno / hotovo / vynecháno), RPE, pocity, vazba na aktivitu |
| `workouts` | id | strukturovaný trénink (kroky, cíle tempa/tepu), vazba na položku plánu |
| `workout_status` | id tréninku + cíl | kde trénink je (např. v kalendáři Garminu), externí id, čas odeslání, chyba |
| `races` | id | datum, název, vzdálenost, cílový čas |
| `calendar_blocks` | id | rozsah dat, typ (dovolená, služebka, nemoc), poznámka |
| `profile` | klíč + platnost od | tepové zóny, tréninková tempa, PB, cíle, váha – s historií |
| `expenses` | id | datum/měsíc, kategorie (trénink, výživa, vybavení), částka |
| `job_runs` | id | modul, job, začátek, konec, výsledek, počty záznamů |

Moduly smí přidat vlastní pomocné tabulky s prefixem `m_<id>_` (např. surová data tabulky),
nikdy ale neupravují schéma kanonických tabulek.

## 6. Technické řešení

### 6.1 Moduly v Rustu, zapínané za běhu

- Cargo workspace:
  ```
  crates/runlab-core       doména, úložiště, registr, plánovač, události, web shell
  crates/runlab-app        binárka: jádro + seznam modulů
  modules/garmin-bridge    Rust adaptér na Python most
  modules/sheet            trenérčina tabulka
  modules/…                další moduly
  services/garmin-bridge   Python most (samostatný kontejner)
  ```
- Modul = Rust crate s jednou funkcí, která vrací objekt s traitem `Module` (manifest, joby, routy,
  widgety, implementace schopností).
- Všechny moduly se standardně zkompilují do jedné binárky; **zapínají a vypínají se v nastavení za běhu**.
  Cargo feature umožní modul z buildu úplně vyřadit (menší obraz), ale běžně to není potřeba.
- Proč ne každý modul jako samostatný kontejner: víc kontejnerů, víc sítí a klíčů, složitější nasazení
  na NAS. Proč ne WASM pluginy: pro jednoho uživatele zbytečná složitost.

### 6.2 Externí služby jsou závislosti modulů, ne moduly

Python Garmin most, n8n, Google, OpenAI jsou **externí služby**. Modul je tenký Rust adaptér, který s nimi
mluví a převádí data na kanonický model. Výměna služby (oficiální Garmin API místo mostu) = nový modul
se stejnými schopnostmi, zbytek aplikace se nemění.

### 6.3 Dvě cesty, jak dostat data dovnitř

1. **Pull:** modul má job, který si data stáhne (garmin-bridge volá most).
2. **Push:** externí nástroj pošle data na ingest API (n8n přečte Google tabulku a pošle ji modulu `sheet`
   na `POST /m/sheet/import`, nebo kanonické záznamy přímo na `POST /api/ingest/…`).

### 6.4 Pravidla, která hlídají testy

- Jádro se sestaví a projde testy bez jediného modulu (`cargo test -p runlab-core`, build s `--no-default-features`).
- Každý modul má testy proti jádru s falešnou externí službou.
- Modul nesmí importovat jiný modul (kontrola v CI přes `cargo tree`).

## 7. Mapa modulů

| Modul | Schopnosti | Externí závislost | Stav |
|---|---|---|---|
| `garmin-bridge` | ActivitySource, HealthSource, WorkoutTarget | Python most `garmin-connect` | most hotový, adaptér přesunout z jádra |
| `sheet` | PlanSource | Google tabulka (přes n8n push, později přímo Google API) | další na řadě |
| `fit-import` | ActivitySource | nahraný FIT/GPX soubor | později, záloha bez Garminu |
| `plan-parser` | PlanTransformer | – (deterministický parser zkratek) | později |
| `plan-ai` | PlanTransformer | OpenAI / Anthropic / lokální model | později (dnes dělá n8n) |
| `notion-mirror` | Mirror | Notion API | jen pokud bude Notion jako doplněk |
| `race-prep` | View | – (races, plan, activities, profile) | fáze 3 |
| `progress` | View | – (activities, profile, predikce) | fáze 3 |
| `readiness` | View | – (health_daily, activities) | fáze 3 |
| `costs` | View | – (expenses) | s modulem sheet |
| `garmin-official` | ActivitySource, HealthSource, WorkoutTarget | oficiální Garmin API | jen pokud bude dostupné |

## 8. Postup přestavby

1. **Workspace a jádro:** rozdělit současný `core/` na `runlab-core` a `runlab-app`, zavést kanonické
   tabulky (`source`, `external_id`), registr modulů, plánovač a stránku Moduly. Garmin sync přesunout
   z jádra do modulu `garmin-bridge`. Výsledek se chová stejně jako dnes.
2. **Ruční zápis a kalendář plánu v jádru** – ověření, že jádro dává smysl bez modulů.
3. **Modul `sheet`** (+ n8n workflow, které pošle tabulku).
4. **Pohledy** (`race-prep`, `progress`, `readiness`, `costs`) a `WorkoutTarget` v `garmin-bridge`
   jako náhrada Notion v toku plán → hodinky (viz ROADMAP).

## 9. Otevřené otázky

- Konfigurace modulů: jen soubor `runlab.toml` + env, nebo i úprava z webu (pak se ukládá do `data/`)?
  Návrh: zapnutí/vypnutí a netajná nastavení z webu, tajné hodnoty jen env.
- Zda chceš na webu přihlášení (dnes žádné, jen domácí síť / VPN).
