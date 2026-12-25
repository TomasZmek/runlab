# runlab

Rychlý osobní web nad daty z Garminu. Garmin Connect slouží jen jako zdroj dat a cesta k hodinkám,
analýza a plánování běží u mě.

## Architektura

```
hodinky ⇄ Garmin Connect ⇄ garmin-connect (Python most) ⇄ core (Rust) ⇄ prohlížeč
                                     ⇅                        │
                                    n8n               Parquet soubory (/data)
```

| Část | Jazyk a knihovny | Úkol |
|---|---|---|
| `services/garmin-bridge/` | Python 3.12, standardní knihovna, `garminconnect` 0.3.22 | jediný přístup ke Garminu pro runlab i n8n: čtení, zápis běžeckých tréninků a kalendáře |
| `crates/runlab-core/` | Rust 2021, axum 0.8, Polars 0.50 | jádro: úložiště, web shell (nezná žádný modul) |
| `crates/runlab-app/` | Rust 2021, tokio | spustitelná aplikace: jádro + moduly, stránky |
| `web/` | TypeScript, Svelte 5, Vite | webová aplikace pod `/app` nad JSON API jádra (#75); jediné uživatelské rozhraní (staré HTML stránky odstraněny v #81) |
| `modules/garmin-bridge/` | Rust, reqwest (rustls) | modul: aktivity a zdraví z Garmin mostu |

Most nemá žádnou logiku ani úložiště, jen hlídá vstupy a nepouští ven chyby Garminu (mohou obsahovat
tokeny nebo URL). Veškerá data a rozhodování jsou v Rustu, integrace (Google, OpenAI, Gmail) v n8n.

## Garmin most (`services/garmin-bridge/server.py`)

Všechno kromě `/health` vyžaduje hlavičku `Authorization: Bearer <GARMIN_API_KEY>`.
Odpověď je `{"data": …}`, chyba `{"error": "KÓD: popis"}` (`GARMIN_LOGIN_REQUIRED`, `GARMIN_RATE_LIMIT`, …).

| Cesta | Kdo | Garmin metoda |
|---|---|---|
| `GET /activities?start&limit`, `GET /workouts?start&limit` | n8n | `get_activities`, `get_workouts` |
| `GET /activities/{id}[/laps\|steps\|details\|hr-zones\|splits]` | n8n, runlab | detail aktivity |
| `GET /workouts/{id}`, `GET /devices` | n8n | |
| `GET /calendar?start&end` (max 90 dní) | n8n | `get_scheduled_workouts_by_period` |
| `POST /workouts`, `PUT /workouts/{id}` (jen běh) | n8n | `upload_workout`, `update_workout` |
| `POST /workouts/{id}/schedule`, `POST /workouts/{id}/push` | n8n | naplánování, odeslání do hodinek |
| `PUT /calendar/{id}`, `DELETE /calendar/{id}` | n8n | přesun, zrušení naplánování |
| `GET /activities/by-date?start&end` (max 366 dní) | runlab | `get_activities_by_date` |
| `GET /wellness/{hrv\|rhr\|sleep\|readiness\|training-status\|max-metrics}?day` | runlab | denní zdraví |
| `GET /wellness/body-battery?start&end` (max 31 dní), `GET /race-predictions` | runlab | |
| `GET /hr-zones` | runlab | aktuální nastavení tepových zón v Garmin Connect (`get_heart_rate_zones`) |
| `GET /events?start&end` (max 366 dní) | runlab | závody a cíle z kalendáře Garminu (`get_calendar_events`) |

Mazání tréninků most záměrně nenabízí. Endpointy, které volá n8n, se nesmí měnit (hlídají je testy).

## Úložiště

Žádná SQL databáze. Každá kanonická tabulka je jeden Parquet soubor, zápis je atomický
(zapíše se `.tmp` a přejmenuje se) a sloučení jde podle klíče, novější řádek vyhrává.
Schémata jsou v `crates/runlab-core/src/schema.rs` (popis v docs/BLUEPRINT.md kap. 5):
`activities`, `activity_laps`, `health_daily`, `plan_entries`, `workouts`, `workout_status`, `races`,
`calendar_blocks`, `profile`, `expenses`, `job_runs`.

- Každý záznam má `athlete_id` a `source` (modul nebo `manual`); `id` = `{source}:{external_id}`,
  takže dva zdroje se nepřepisují. Zápis s neznámým sloupcem nebo prázdným klíčem se odmítne.
- Stejný běh z více zdrojů se při zobrazení spáruje (start do 2 min, délka ±10 %) a ukáže se ze zdroje
  s nejvyšší důvěrou; u zdraví se bere jeden zdroj na den.
- Verze schémat jsou v `_meta.json`. Při startu se spustí migrace; data z doby před kanonickým modelem
  (`activities.parquet` s číselným id, `wellness.parquet`) se převedou a původní soubory zůstanou jako
  `*.v0.parquet`. Data z novější verze runlabu starší verze odmítne otevřít.

Analytika (týdenní a měsíční objem) jsou lazy dotazy v Polars (`group_by`, `agg`, `sort`).

## Moduly

Modul implementuje trait `runlab_core::module::Module` (manifest, kontrola konfigurace, routy s JSON daty
pro webovou aplikaci, karty na přehled, data k detailu aktivity, joby, reakce na události)
a zaregistruje se ve funkci `modules()` v `crates/runlab-app/src/main.rs`. Zapíná a vypíná se za běhu
na stránce Moduly; stav a netajná nastavení se ukládají do `data/settings.json`. Tajné hodnoty
(klíče) se čtou jen z env, web u nich ukáže jen „nastaveno / chybí“. Vypnutý modul nemá menu, karty
ani routy, jeho data zůstanou. Podrobně docs/BLUEPRINT.md kap. 4.

| Modul | Co dělá |
|---|---|
| `garmin-bridge` | joby „aktivity“ (včetně VO2max), „zdravi“, „detaily“ (kola a časové řady pro grafy a mapu; hned po importu nových aktivit a pak postupně celá historie, 20 aktivit za běh, nejnovější první), „predikce“ (závodní časy do profilu, při změně) „hodinky“ (převedené tréninky z plánu od zítřka na 13 dní do kalendáře Garminu a do hodinek, s cíli tempa a tepu podle zón; značka `#r` v popisu hlídá duplicity, tréninky od n8n převezme, nic nemaže; výchozí režim `nasucho` nic nezapíše, viz `GARMIN_PUSH`) a „kalendar“ (tréninky naplánované v kalendáři Garminu na týden zpět a šest týdnů dopředu, v Kalendáři u dne s ikonou hodinek; trénink z plánu na příští dva týdny, který v hodinkách chybí, se zvýrazní) přes Garmin most; ve výchozím stavu zapnutý |
| `sheet` | import tabulky trenérky (#19): plán po dnech, tempa a PB z dotazníku, závody a blokace z Poznámek, měsíční platby. Data posílá n8n na `POST /m/sheet/import` (token `sheet:write`), přijímá i surovou odpověď Google Sheets API `values:batchGet`. Co z tabulky zmizí, zmizí i z runlabu; úpravy plánu v runlabu (vazba na aktivitu, stav, RPE) zůstávají. Sloupce A:B dotazníku (osobní a zdravotní údaje) se nečtou. Ukázka: `dev/sheet_sample.json` |
| `progress` | vývoj výkonnosti (#24): stránka Výkonnost a karta na přehledu. Predikce časů z Garminu (5 km až maraton, s historií a změnou za 3 měsíce) vedle osobních rekordů a temp z dotazníku trenérky, VO2max z běhů, tempo běhů v aerobním pásmu tepu (Z2 z laktátového testu platného v den běhu, bez testu 70–80 % maxima) po měsících, měsíční objem, počet běhů od 15 km a nejdelší běh. Jen čte, oprávnění `progress:read`. |
| `costs` | náklady na trénink (#26): stránka Náklady se součty za rok a po měsících podle kategorií (graf a tabulka, srovnání s loňskem, nezaplacené platby podle tabulky) a karta na přehledu. Čte `expenses` (platby z modulu `sheet`); vybavení, startovné, cestovné a další výdaje jde zapsat ručně (zdroj `costs`, smazat jde jen ty). Oprávnění `costs:read`, `costs:write`. |
| `readiness` | zátěž a regenerace (#25): stránka Regenerace a karta na přehledu. Poměr akutní (7 dní) a chronické (28 dní) zátěže z TRIMP (průměrný tep, klidový tep z denního zdraví, maximální z laktátového testu platného v den aktivity, jinak z profilu nebo naměřený), HRV, klidový tep a spánek za 7 dní proti 28dennímu základu, grafy za 42 dní (zátěž, poměr, HRV, klidový tep, body battery), plán na dnešek a zítřek a krátké doporučení. Jen čte, oprávnění `readiness:read`. |
| `race-prep` | příprava na závody (#23): stránka Příprava (nejbližší závod je i na přehledu). U nadcházejících závodů odpočet, cílové tempo z cílového času, tempo z dotazníku trenérky, km po týdnech a nejdelší běh za posledních 8 týdnů (v % vzdálenosti závodu), zbývající tréninky z plánu; u proběhlých výsledek (běh ze dne závodu) proti cíli. Jen čte (`races`, aktivity, plán, profil), oprávnění `race-prep:read`. |
| `plan-parser` | převod plánu na tréninky (#29): běžecké zápisy trenérky (`R2km, prot., ABC 5min, 2x rov., intervaly: 6x1km (@5:45) s p-2min, V2km`, fartlek, střídavý běh, kopce, volný běh…) převede bez AI na kroky s délkou a tempem do tabulky `workouts`; v Kalendáři je v detailu tréninku náhled kroků, co nejde převést jednoznačně, je „ke kontrole“ s důvodem. Pravidla jako dosavadní převod v n8n (dolní hodnota rozsahu, `6:45+`, `cca 7:00`, dopočet fartleku). Běží po každé změně plánu a jednou za hodinu, plán od týdne zpět. Na vlastních zápisech mimo git: `PLAN_TEXTS=soubor cargo test -p runlab-mod-plan-parser zapisy -- --ignored --nocapture` |
| `activity-map` | mapa trasy v detailu aktivity (Leaflet přibalený v modulu). Podklady OpenStreetMap stahuje runlab přes `/m/activity-map/dlazdice/…` a drží je 30 dní v `data/cache/activity-map/`, prohlížeč s OSM nemluví. Funguje kdekoli na světě, stáhnou se jen dlaždice míst, kde jsi běžel. Ve výchozím stavu zapnutý; vypnout jde na stránce Moduly (pak runlab nic na OSM neposílá). Mapy.com (#58) a Google (#59) připravujeme |
| `costs` | náklady na trénink (#26): stránka Náklady se součty za rok a po měsících podle kategorií (graf a tabulka, srovnání s loňskem, nezaplacené platby podle tabulky) a karta na přehledu. Čte `expenses` (platby z modulu `sheet`); vybavení, startovné, cestovné a další výdaje jde zapsat ručně (zdroj `costs`, smazat jde jen ty). Oprávnění `costs:read`, `costs:write`. |

Moduly se do binárky kompilují jako cargo features aplikace (`mod-garmin-bridge`, `mod-activity-map`, `mod-sheet`, výchozí).
`cargo build -p runlab-app --no-default-features` sestaví samotné jádro. Modul závisí jen na
`runlab-core`, nikdy na jiném modulu; hlídá to `scripts/check-modules.sh` v CI.

## Synchronizace (joby)

- Moduly deklarují joby, jádro je spouští v jejich intervalu jen u zapnutého modulu, nikdy dvakrát
  souběžně. Každý běh se zapíše do tabulky `job_runs` (stránka Joby).
- Tlačítko Synchronizovat (`POST /sync`) spustí hned všechny joby zapnutých modulů.
- `garmin-bridge`: po startu a pak každých 30 minut. První běh stáhne aktivity od `SYNC_FROM`
  (po 60denních oknech) a 30 dní zdravotních dat, další běhy posledních 14 dní aktivit a 3 dny zdraví.

## HTTP rozhraní

| Cesta | Popis |
|---|---|
| `GET /app/…` | webová aplikace (sestavený `web/`); neznámá cesta bez přípony vrací `index.html` |
| `GET /`, `/activities`, `/aktivity/…`, `/kalendar`, `/plan…`, `/zavody`, `/moduly`, `/joby`, `/ucet`, `/uzivatele`, `/tokeny`, `/audit`, `/m/<modul>` | staré adresy stránek: trvale přesměrují (308) na odpovídající stránku pod `/app` |
| `GET /api/volume?period=week\|month` | JSON: období, km, hodiny, počet běhů |
| `POST /api/ingest/{tabulka}` | zápis řádků do kanonické tabulky z n8n či skriptu (token `ingest:<tabulka>`, viz níže) |
| `POST /sync` | spustí hned všechny joby zapnutých modulů; JSON `{results}`, při chybě jobu 502 s `error` |
| `POST /m/sheet/import` | import tabulky trenérky z n8n (token `sheet:write`) |
| `/m/<modul>/…` | routy modulů (u vypnutého modulu 404) |
| `GET/POST /login`, `POST /login/kod`, `POST /odhlasit` | přihlášení (i druhý faktor) a odhlášení |
| `GET/POST /prvni-spusteni` | vytvoření prvního správce (jen dokud žádný uživatel neexistuje) |
| `GET /health` | `ok` (veřejné, pro healthcheck) |
| `GET /api/v1/me` | JSON: přihlášený uživatel, role, CSRF token pro zápisy, co smí (synchronizace, uživatelé, tokeny) |
| `GET /api/v1/prehled` | JSON přehledu (oprávnění `activities:read`): týden plán proti skutečnosti s napárovanými aktivitami, čas v pohybu proti minulému týdnu, km po týdnech za rok (i týdny bez běhu), HRV / klidový tep / spánek (poslední hodnota, průměr 7 a 28 dní), nejbližší závod, poslední aktivity a karty modulů |
| `GET /api/v1/aktivity` | JSON seznamu aktivit (oprávnění `activities:read`), od nejnovější po 30: filtr `typ` (`beh`, `kolo`, `plavani`, `chuze`, `posilovani`, `jine`), `q` (název), `od` / `do` (datum), `strana`; součty za celý filtr |
| `POST /api/v1/aktivity`, `DELETE /api/v1/aktivity/{id}` | ruční zápis aktivity (`source = manual`) a smazání ručně zapsané (`activities:write`, JSON) |
| `GET /api/v1/aktivity/{id}` | JSON detailu aktivity: souhrn, položka plánu, kola, tepové zóny, časové řady zúžené na nejvýš 1200 bodů (tempo vyhlazené přes 30 s) a data modulů (`modules`, např. dlaždice mapy) |
| `GET /api/v1/kalendar?mesic=YYYY-MM` | JSON kalendáře (oprávnění `plan:read`): měsíc po týdnech, v každém dni položky plánu se stavem (splněno, bez aktivity, vynecháno, volno), aktivity, závody a blokace; souhrn km a splněných tréninků za týden i měsíc |
| `POST /api/v1/plan`, `POST` / `DELETE /api/v1/plan/{id}` | zápis, úprava (jen poslaná pole; u importovaných položek jen stav, RPE, pocity a vazba na aktivitu) a smazání ruční položky plánu (`plan:write`, JSON) |
| `GET /api/v1/plan/hodinky?from=&to=` | plán pro workflow n8n „plán do hodinek“ (místo Notion): položky s druhem tréninku, stavem, dnem běhu a dnem podle tabulky (přesun „přesun na neděli“ ve skutečnosti), plus tepové zóny platné dnes; výchozí rozsah dnes + 13 dní, nejvýš 120 dní (`plan:read`) |
| `POST /api/v1/kalendar/blokace`, `DELETE /api/v1/kalendar/blokace/{id}` | zápis a smazání ruční blokace (`plan:write`, JSON) |
| `GET /api/v1/zavody`, `POST /api/v1/zavody`, `DELETE /api/v1/zavody/{id}` | závody rozdělené na nadcházející a proběhlé, zápis a smazání ručního závodu (`plan:read` / `plan:write`, JSON) |
| `GET /api/v1/zony`, `POST /api/v1/zony`, `DELETE /api/v1/zony/{platí_od}` | tepové zóny z laktátového testu s historií (aktivita se počítá podle zón platných v její den, bez testu podle nastavení zón v Garmin Connect, bez obojího po 10 % z max. tepu); `garmin` = poslední načtené nastavení z Garminu, zápis a smazání (`plan:read` / `plan:write`) |
| `POST /api/v1/zony/import` | tělo = PDF protokol laktátového testu (VitMed): vrátí návrh zón, prahů a kroků testu k uložení, nic neukládá; jméno ani datum narození se nečtou (`plan:write`, max. 10 MB) |
| `GET /api/v1/moduly`, `POST /api/v1/moduly/{id}/zapnout` · `/vypnout` · `/nastaveni`, `POST /api/v1/moduly/duvera` | stav modulů, zapnutí a vypnutí, netajná nastavení a pořadí důvěry zdrojů (`modules:read` / `modules:manage`, JSON; tajné hodnoty API nevrací) |
| `GET /api/v1/joby`, `POST /api/v1/joby/{modul}/{job}` | joby zapnutých modulů a posledních 50 běhů; spuštění jobu na pozadí, 202 (`jobs:read` / `jobs:run`) |
| `GET /api/v1/ucet`, `POST /api/v1/ucet/heslo`, `POST /api/v1/ucet/2fa` | vlastní účet: změna hesla, druhý faktor (TOTP, záložní kódy jen jednou); jen po přihlášení, ne API tokenem |
| `GET/POST /api/v1/uzivatele`, `POST /api/v1/uzivatele/{jméno}/{akce}` | správa uživatelů: role, blokace, nové heslo (jen v odpovědi), vypnutí 2FA (`users:manage`) |
| `GET/POST /api/v1/tokeny`, `DELETE /api/v1/tokeny/{id}` | API tokeny; hodnota nového tokenu jen v odpovědi na vytvoření (`tokens:manage`) |
| `GET /api/v1/tokeny/opravneni` | známá oprávnění pro tokeny (jádro, moduly, `ingest:<tabulka>`) s popisem a příznakem, jestli je smí role přihlášeného dát (`tokens:manage`) |
| `GET /api/v1/audit` | posledních 300 událostí auditu (`users:manage`) |
| `GET /m/<modul>/data` | data stránky modulu pro webovou aplikaci (`readiness`, `progress`, `race-prep`, `costs`, `sheet`; oprávnění `<modul>:read`) |
| `POST /m/costs/data`, `DELETE /m/costs/data/{id}` | zápis a smazání ručního výdaje (`costs:write`, JSON) |
| `GET /api/v1/nav` | JSON: menu podle zapnutých modulů a oprávnění, skupiny `trenink` / `analyza` / `sprava`; `legacy` = položka modulu bez stránky ve webové aplikaci |

Webová aplikace (`/app`) je za přihlášením: relace z cookie, zápisy z ní nesou hlavičku `X-CSRF-Token`.

### Webová aplikace (`web/`)

Svelte 5 + Vite + TypeScript, bez serverového renderování: build je statický adresář, který servíruje jádro
(`RUNLAB_WEB`). V Docker obrazu se staví v samostatné fázi, na NASu Node není potřeba. Vývoj:

```
cd web && npm ci
npm run dev          # http://localhost:5173/app/, API a přihlášení jdou na runlab (RUNLAB_URL, výchozí 127.0.0.1:8080)
npm run check        # typy a Svelte kontroly
npm run build        # web/dist, odkud ho runlab servíruje (cargo run v kořeni repozitáře)
```

Design tokeny (barvy, mezery, písmo, světlý a tmavý režim) jsou v `web/src/app.css`. Písma Inter a Space Grotesk
jsou součástí buildu, aplikace nic nestahuje z cizích serverů.

## Přístup

Celá aplikace je za přihlášením (docs/BLUEPRINT.md kap. 6), veřejné jsou jen `/login`, `/prvni-spusteni` a `/health`.

- **První spuštění:** dokud neexistuje uživatel, web nabídne jen vytvoření správce, a to s jednorázovým
  kódem, který runlab vypíše do logu kontejneru (`jednorázový kód: …`).
- **Role:** správce (vše), sportovec (vlastní data, synchronizace, čtení nastavení), trenér (čtení dat,
  zápis do plánu), jen čtení. Oprávnění `oblast:akce` kontroluje jedna vrstva pro všechny routy
  (`runlab_core::auth::required_permission`), routy modulů `/m/<id>/…` chtějí `<id>:read` / `<id>:write`.
- **Relace:** na serveru (`data/auth/`, přežije restart), cookie `HttpOnly`, `SameSite=Strict`,
  `Secure` za HTTPS proxy (`X-Forwarded-Proto: https`). Formuláře nesou CSRF token (doplní ho jádro samo).
- **Hesla:** Argon2id, aspoň 10 znaků. Po 5 špatných pokusech je účet na 15 minut zamčený,
  z jedné adresy max. 20 neúspěchů za 15 minut.
- **Druhý faktor (TOTP):** volitelně na stránce Účet: QR kód pro aplikaci (Aegis, Google Authenticator,
  1Password, Bitwarden…), 10 jednorázových záložních kódů. Kód nejde použít dvakrát, špatné kódy se počítají
  do zámku účtu. Správce ho může uživateli vypnout na stránce Uživatelé.
- **API tokeny** (stránka Tokeny, správce) pro n8n a skripty: hlavička `Authorization: Bearer rl_…`,
  rozsah oprávnění (`activities:read`, `jobs:run`, `oblast:*`…), volitelná platnost. Token nesmí víc než role
  uživatele, který ho vytvořil; ukládá se jen otisk, hodnota se ukáže jednou. CSRF se u tokenu nekontroluje.
- **Ingest API** pro data, která runlab sám nestahuje (plán z tabulky přes n8n, jiné hodinky, váha…):
  `POST /api/ingest/<tabulka>` s tokenem `ingest:<tabulka>` a tělem
  `{"source": "n8n-sheet", "rows": [{"external_id": "2026-01-05", "date": "2026-01-05", "text": "10 km volně"}]}`.
  Řádky se ověří proti schématu (neznámý sloupec, špatný typ, chybějící klíč nebo duplicita = 400 a nezapíše se nic),
  `athlete_id` a `id` (`source:external_id`) doplní jádro, opakované poslání stejné řádky přepíše. `source` nesmí být
  `manual` ani id modulu; `job_runs` přes ingest nejde; max. 5000 řádků. Odpověď `{"table", "source", "rows"}`, každý zápis v auditu.
- **Audit** (stránka Audit, správce): přihlášení i neúspěšná, změny účtů, rolí, tokenů a modulů, ruční
  spuštění jobů. Bez hesel, tokenů a dat; `data/auth/audit.jsonl`.
- **Obnova přístupu:** v terminálu kontejneru `runlab admin reset-password <jméno>` (vypíše nové heslo,
  zruší relace), `runlab admin disable-2fa <jméno>` (ztracený telefon), přehled účtů `runlab admin users`.

## Konfigurace (proměnné prostředí)

| Proměnná | Výchozí | Význam |
|---|---|---|
| `RUNLAB_DATA` | `./data` (v kontejneru `/data`) | složka s Parquet soubory |
| `GARMIN_URL` | `http://garmin-connect:8000` | adresa Garmin mostu (lze změnit i na stránce Moduly) |
| `MAP_PROVIDER` | `osm` | mapové podklady modulu activity-map (zatím jen `osm`) |
| `MAP_TILE_URL` | `https://tile.openstreetmap.org/{z}/{x}/{y}.png` | adresa dlaždic OSM, např. vlastní dlaždicový server |
| `GARMIN_API_KEY` | (povinné) | sdílený klíč mostu, aspoň 32 znaků, v `.env` |
| `BIND` | `0.0.0.0:8080` | kde web poslouchá |
| `RUNLAB_WEB` | `web/dist` (v kontejneru `/usr/share/runlab/web`) | sestavená webová aplikace servírovaná pod `/app` |
| `SYNC_FROM` | před rokem | odkud stáhnout historii při prvním běhu (lze změnit i na stránce Moduly) |
| `GARMIN_PUSH` | `nasucho` | tréninky z plánu do hodinek: `vypnuto`, `nasucho` (jen spočítá, co by poslal), `zapisovat` |
| `GARMIN_DEVICE_ID` | (prázdné) | hodinky pro odeslání; prázdné = jediné nebo hlavní zařízení |
| `SHEET_RACES` | `ne` | `ano` = brát závody i z listu Poznámky v tabulce; jinak jsou závody jen z Garmin Connect (jeden den = jeden závod) |
| `GARMINTOKENS` | `/data/tokens` | složka s Garmin tokenem (most) |

## Přihlášení a bezpečnost

- Heslo ani MFA kód nejsou v kódu, v proměnných ani v obrazech. Jednorázově je zadáváš ručně
  příkazem `login.py`, uloží se jen token do `data/tokens`.
- Most nemá publikovaný port, dosáhne na něj jen `core` a n8n přes síť `garmin-bridge`, a jen s klíčem.
- Web nemá přihlášení. Patří jen do domácí sítě nebo za VPN, nevystavuj ho do internetu.

## Spuštění

**Na NASu** z hotových obrazů (ghcr.io, amd64 i arm64): `deploy/docker-compose.yml` + `deploy/.env.example`.
Návod včetně Dockhandu a náhrady stávajícího kontejneru `garmin-connect`: [deploy/README.md](deploy/README.md).

**Ze zdrojáků** (vývoj, vlastní build) kořenový `docker-compose.yml`:

```
cp .env.example .env                                     # a nastav GARMIN_API_KEY
mkdir -p data/tokens data/parquet
docker network create garmin-bridge                      # jen pokud ještě neexistuje
docker compose run --rm -it garmin-connect /runtime/venv/bin/python /app/login.py   # jednorázově
docker compose up -d --build
```

Web: `http://nas:8080`.

## Vydání

`main` obsahuje jen vydané verze. Vydání je automatické:
1. na `develop` zvýšit verzi v `Cargo.toml` (`[workspace.package] version`) a přidat poznámky
   `docs/releases/vX.Y.Z.md`;
2. PR `develop` → `main`, merge.

Push do `main` spustí `.github/workflows/docker.yml`: když tag `vX.Y.Z` ještě neexistuje, postaví oba obrazy
nativně na amd64 i arm64 runneru, publikuje je na `ghcr.io/tomaszmek/runlab-core` a
`ghcr.io/tomaszmek/runlab-garmin` (tagy `vX.Y.Z`, `latest`, krátký hash) a vytvoří tag a GitHub Release
s poznámkami. Chybějící poznámky k nové verzi workflow zastaví hned na začátku. Stačí `GITHUB_TOKEN`,
žádné tajné hodnoty.
Nový balíček na ghcr.io je soukromý: po prvním vydání ho v GitHubu přepni na veřejný
(Packages → balíček → Package settings → Change visibility).

## CI

`.github/workflows/test.yml` pouští na každý push testy mostu (`python -m unittest` v `services/garmin-bridge/`)
a `cargo test` + `cargo clippy` celého workspace, kontroly modularity, kontrolu a build webové aplikace
(`npm run check`, `npm run build` ve `web/`) a u PR zkušební sestavení obou obrazů.
`.github/workflows/docker.yml` publikuje obrazy při vydání (viz výše).

## Stav

Hotovo: Garmin most sdílený s n8n, sync aktivit a zdraví, přehled týdnů a měsíců, seznam aktivit, `/api/volume`.
Převod plánu z tabulky do hodinek dělá zatím n8n. Další kroky jsou v docs/ROADMAP.md.
Parsování zdravotních dat je psané podle dokumentace a neověřené na skutečných odpovědích Garminu.
