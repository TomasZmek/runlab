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
6. **Vypnutí modulu je konfigurace, ne zásah do kódu.** Vypnutý modul nemá joby, routy, menu ani karty na přehledu.

## 2. Vrstvy

```
┌──────────────────────────── moduly (volitelné) ─────────────────────────────┐
│ zdroje            cíle               převodníky        pohledy               │
│ garmin-bridge     garmin-bridge      plan-parser       race-prep             │
│ sheet             notion-mirror      plan-ai           progress, readiness   │
│ fit-import        …                  …                 costs, activity-map   │
│ garmin-official                                                              │
└───────────────▲──────────────────────────▲────────────────────▲─────────────┘
                │ capability traity        │ události           │ routy, karty
┌───────────────┴──────────────────────────┴────────────────────┴─────────────┐
│ JÁDRO                                                                       │
│ doménový model · úložiště (Parquet) · registr modulů · plánovač jobů ·      │
│ přístup · události · nastavení · web shell · ingest API · ruční zápis       │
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
| **Nastavení a tajné hodnoty** | zapnutí/vypnutí modulů a netajná nastavení se mění na webu a ukládají do `data/settings.json`. Tajné hodnoty jen z env / souborů ve svazku, nikdy v Parquet, v nastavení ani v gitu; web u nich ukáže jen „nastaveno / chybí“. |
| **Přístup** | uživatelé, role, oprávnění, přihlášení, API tokeny, audit (kap. 6). Platí pro všechny stránky a API včetně modulových. |
| **Webová aplikace** | `web/` nad JSON API (`/api/v1`, `/m/<modul>/data`): navigace složená z registrovaných modulů, přehled s kartami modulů, stránka *Moduly* (zapnout/vypnout, stav, poslední běh, chyby). Server HTML neskládá (#75, #81). |
| **Ingest API** | `POST /api/ingest/{tabulka}` pro kanonické záznamy s API tokenem s oprávněním `ingest:<tabulka>`. Externí nástroje (n8n, skripty) tak můžou plnit data bez vlastního Rust modulu. |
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
| `View` | data stránek pro webovou aplikaci, karty na přehled, položky menu | race-prep, progress, costs |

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
routes:        /m/garmin-bridge/…   (vlastní JSON routy, volitelné)
activity_data: data k detailu aktivity ve webové aplikaci (`Module::activity_data`, JSON v /api/v1/aktivity/{id})
cards:         karty s čísly na přehled webové aplikace (`Module::cards`, JSON v /api/v1/prehled)
permissions:   garmin:sync, garmin:push-workout
depends_on:    externí služba garmin-connect (ne jiný modul)
```

### 4.3 Životní cyklus

`nenainstalovaný` → `vypnutý` → `zapnutý` (→ `chyba`, zobrazí se na stránce Moduly).
Zapnutí: ověří konfiguraci a připojení, zaregistruje joby, routy a karty.
Vypnutí: zastaví joby, skryje routy a karty, data ponechá.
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
| `users`, `roles`, `api_tokens`, `sessions` | id | přístup (kap. 6); hesla a tokeny jen jako otisky |
| `audit_log` | id | kdo, kdy, co (kap. 6.4) |

Všechny datové tabulky mají navíc `athlete_id` (kap. 6.1).

Moduly smí přidat vlastní pomocné tabulky s prefixem `m_<id>_` (např. surová data tabulky),
nikdy ale neupravují schéma kanonických tabulek.

## 6. Řízení přístupu (součást jádra)

Aplikace je zatím pro jednoho člověka, ale přístup se řídí od začátku, aby šlo bez přestavby přidat
další účty (např. trenérku jen pro čtení) a stroje (n8n).

### 6.1 Identity
- **Uživatel:** jméno, heslo (Argon2id), role, stav (aktivní / zablokovaný), volitelně TOTP (druhý faktor).
- **API token:** pro stroje (n8n, skripty). Má název, rozsah oprávnění, platnost; uloží se jen otisk,
  hodnota se ukáže jednou při vytvoření. Posílá se v `Authorization: Bearer …`.
- **Sportovec (`athlete`):** čí jsou data. Teď jeden, ale kanonické tabulky mají sloupec `athlete_id`,
  aby šlo později přidat dalšího bez migrace. Uživatel má přístup k jednomu nebo víc sportovcům.

### 6.2 Role a oprávnění
Oprávnění mají tvar `oblast:akce`. Role je pojmenovaný seznam oprávnění.

| Role | Oprávnění |
|---|---|
| `admin` | vše, včetně `users:manage`, `modules:manage`, `tokens:manage`, mazání dat |
| `athlete` | čtení a zápis vlastních dat (`activities:*`, `plan:*`, `health:read`, …), ruční spuštění syncu |
| `coach` | čtení dat sportovce, zápis do plánu a komentářů (`plan:write`), žádná nastavení |
| `viewer` | jen čtení |

Moduly v manifestu deklarují svá oprávnění (např. `garmin:push-workout`, `sheet:write`, `costs:read`)
a každou routu i kartu jimi označí. Jádro je kontroluje centrálně, modul si přihlášení neřeší sám.
Vypnutý modul svá oprávnění nemá, odebrání modulu je z rolí odstraní.

### 6.3 Přihlášení a relace
- Formulář jméno + heslo (+ TOTP, je-li zapnuté). Relace na serveru, cookie `HttpOnly`, `SameSite=Strict`,
  `Secure` za HTTPS; přežije restart (uložená v `data/`). Formuláře chráněné proti CSRF.
- Omezení pokusů o přihlášení (zpomalení a dočasné zablokování).
- **První spuštění:** dokud neexistuje žádný uživatel, web nabídne jen vytvoření admina, a to po zadání
  jednorázového kódu, který jádro vypíše do logu kontejneru. Nikdo jiný v síti si tak admina nevytvoří.
- Obnova přístupu: příkaz v kontejneru (`runlab admin reset-password <jméno>`), ne e-mail.
- Externí přihlášení (OIDC, např. Authelia/Authentik na NASu) bude **modul** `auth-oidc`. Místní účty
  v jádru zůstanou vždy jako záloha.

### 6.4 Audit
Tabulka `audit_log`: přihlášení (i neúspěšná), změny uživatelů, rolí, tokenů a modulů, mazání dat,
odeslání tréninku do hodinek. Hesla, tokeny ani obsah dat se do auditu nepíšou.

### 6.5 Síť
Přihlášení nenahrazuje síťovou ochranu: web dál patří do domácí sítě / VPN, HTTPS dělá reverzní proxy
na NASu. Garmin most a další interní služby zůstávají bez publikovaného portu a s vlastním klíčem.

## 7. Technické řešení

### 7.1 Moduly v Rustu, zapínané za běhu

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
  karty, data k aktivitě, implementace schopností).
- Všechny moduly se standardně zkompilují do jedné binárky; **zapínají a vypínají se v nastavení za běhu**.
  Cargo feature umožní modul z buildu úplně vyřadit (menší obraz), ale běžně to není potřeba.
- Proč ne každý modul jako samostatný kontejner: víc kontejnerů, víc sítí a klíčů, složitější nasazení
  na NAS. Proč ne WASM pluginy: pro jednoho uživatele zbytečná složitost.

### 7.2 Externí služby jsou závislosti modulů, ne moduly

Python Garmin most, n8n, Google, OpenAI jsou **externí služby**. Modul je tenký Rust adaptér, který s nimi
mluví a převádí data na kanonický model. Výměna služby (oficiální Garmin API místo mostu) = nový modul
se stejnými schopnostmi, zbytek aplikace se nemění.

### 7.3 Dvě cesty, jak dostat data dovnitř

1. **Pull:** modul má job, který si data stáhne (garmin-bridge volá most).
2. **Push:** externí nástroj pošle data na ingest API (n8n přečte Google tabulku a pošle ji modulu `sheet`
   na `POST /m/sheet/import`, nebo kanonické záznamy přímo na `POST /api/ingest/…`).

### 7.4 Pravidla, která hlídají testy

- Jádro se sestaví a projde testy bez jediného modulu (`cargo test -p runlab-core`, build s `--no-default-features`).
- Každý modul má testy proti jádru s falešnou externí službou.
- Modul nesmí importovat jiný modul (kontrola v CI přes `cargo tree`).

## 8. Mapa modulů

| Modul | Schopnosti | Externí závislost | Stav |
|---|---|---|---|
| `garmin-bridge` | ActivitySource, HealthSource, WorkoutTarget | Python most `garmin-connect` | aktivity a zdraví (#10), kola a časové řady (#17), predikce a VO2max (#24), kalendář Garminu (#21), zápis tréninků později |
| `sheet` | PlanSource | Google tabulka (přes n8n push, později přímo Google API) | hotové (#19) |
| `fit-import` | ActivitySource | nahraný FIT/GPX soubor | později, záloha bez Garminu |
| `plan-parser` | PlanTransformer | – (deterministický parser zkratek) | převod a náhled v kalendáři (#29), odeslání do hodinek přes most (#106) |
| `plan-ai` | PlanTransformer | OpenAI / Anthropic / lokální model | později (dnes dělá n8n) |
| `notion-mirror` | Mirror | Notion API | jen pokud bude Notion jako doplněk |
| `race-prep` | View | – (races, plan, activities, profile) | hotové (#23) |
| `progress` | View | – (activities, profile, predikce) | hotové (#24) |
| `readiness` | View | – (health_daily, activities, plan) | hotové (#25) |
| `costs` | View | – (expenses; ruční výdaje se zdrojem `costs`) | hotové (#26) |
| `garmin-official` | ActivitySource, HealthSource, WorkoutTarget | oficiální Garmin API | jen pokud bude dostupné |
| `auth-oidc` | přihlášení přes externího poskytovatele | Authelia / Authentik / jiné OIDC | volitelně |

## 9. Postup přestavby

1. **Workspace a jádro:** rozdělit současný `core/` na `runlab-core` a `runlab-app`, zavést kanonické
   tabulky (`source`, `external_id`, `athlete_id`), registr modulů, plánovač, nastavení a stránku Moduly.
   Garmin sync přesunout z jádra do modulu `garmin-bridge`.
2. **Přístup:** uživatelé, role, přihlášení, první spuštění s jednorázovým kódem, API tokeny, audit.
   Od tohoto kroku je každá stránka a API za přihlášením.
3. **Ruční zápis a kalendář plánu v jádru** – ověření, že jádro dává smysl bez modulů.
4. **Modul `sheet`** (+ n8n workflow, které tabulku pošle s API tokenem s oprávněním `sheet:write`).
5. **Pohledy** (`race-prep`, `progress`, `readiness`, `costs`) a `WorkoutTarget` v `garmin-bridge`
   jako náhrada Notion v toku plán → hodinky (viz ROADMAP).

## 10. Rozhodnutí

- 2026-12-21: zapnutí modulů a netajná nastavení z webu, tajné hodnoty jen env.
- 2026-12-21: řízení přístupu od začátku (účty, role, API tokeny, audit), i když je aplikace zatím pro jednoho.
