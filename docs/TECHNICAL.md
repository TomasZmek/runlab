# Peaka: technický popis

Podrobnosti pro vývoj a provoz: architektura, Garmin most, úložiště, moduly, HTTP rozhraní, přístup a konfigurace.
Přehled projektu je v [README](../README.md) (anglicky) a [README.cs.md](README.cs.md) (česky).

## Architektura

```
hodinky ⇄ Garmin Connect ⇄ garmin-connect (Python most) ⇄ core (Rust) ⇄ prohlížeč
                                     ⇅                        │
                                    n8n               Parquet soubory (/data)
```

| Část | Jazyk a knihovny | Úkol |
|---|---|---|
| `services/garmin-bridge/` | Python 3.12, standardní knihovna, `garminconnect` 0.3.22 | jediný přístup ke Garminu pro Peaku i n8n: čtení, zápis běžeckých tréninků a kalendáře |
| `crates/peaka-core/` | Rust 2021, axum 0.8, Polars 0.50 | jádro: úložiště, web shell (nezná žádný modul) |
| `crates/peaka-app/` | Rust 2021, tokio | spustitelná aplikace: jádro + moduly, stránky |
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
| `GET /activities/{id}[/laps\|steps\|details\|hr-zones\|splits]` | n8n, Peaka | detail aktivity |
| `GET /activities/{id}/weather` | Peaka | počasí během aktivity (`get_activity_weather`, #329); Peaka si uloží jen teplotu, pocitovou teplotu, rosný bod, vlhkost, vítr a popis (°F a mph převede), polohu meteostanice ne |
| `GET /workouts/{id}`, `GET /devices` | n8n | |
| `GET /calendar?start&end` (max 90 dní) | n8n | `get_scheduled_workouts_by_period` |
| `POST /workouts`, `PUT /workouts/{id}` (jen běh) | n8n | `upload_workout`, `update_workout` |
| `POST /workouts/{id}/schedule`, `POST /workouts/{id}/push` | n8n | naplánování, odeslání do hodinek |
| `PUT /calendar/{id}`, `DELETE /calendar/{id}` | n8n | přesun, zrušení naplánování |
| `GET /activities/by-date?start&end` (max 366 dní) | Peaka | `get_activities_by_date` |
| `GET /wellness/{hrv\|rhr\|sleep\|readiness\|training-status\|max-metrics\|summary\|endurance-score\|hill-score}?day` | Peaka | denní zdraví (`summary` = kroky, stres, intenzivní minuty, kalorie celkové, aktivní a bazální a doba nošení hodinek ze součtu pásem stresu, #341; skóre vytrvalosti a kopců, #247) |
| `GET /wellness/body-battery?start&end` (max 31 dní), `GET /race-predictions` | Peaka | |
| `GET /running-tolerance?start&end` (max 31 dní, po dnech; #252) | Peaka | |
| `GET /weigh-ins?start&end` (max 366 dní) | Peaka | vážení: váha Index, ruční zápis v Garmin Connect (#245) |
| `GET /hr-zones` | Peaka | aktuální nastavení tepových zón v Garmin Connect (`get_heart_rate_zones`) |
| `GET /profile` | Peaka | profil sportovce: pohlaví, datum narození, výška, váha, VO2max, laktátový práh (`get_user_profile`) |
| `GET /events?start&end` (max 366 dní) | Peaka | závody a cíle z kalendáře Garminu (`get_calendar_events`) |

Mazání tréninků most záměrně nenabízí. Endpointy, které volá n8n, se nesmí měnit (hlídají je testy).

## Úložiště

Žádná SQL databáze. Každá kanonická tabulka je jeden Parquet soubor, zápis je atomický
(zapíše se `.tmp` a přejmenuje se) a sloučení jde podle klíče, novější řádek vyhrává.
Schémata jsou v `crates/peaka-core/src/schema.rs` (popis v BLUEPRINT.md kap. 5):
`activities`, `activity_laps`, `health_daily`, `plan_entries`, `workouts`, `workout_status`, `races`,
`calendar_blocks`, `profile`, `expenses`, `body_composition`, `wellness`, `activity_feel`, `activity_weather`, `weight`, `insights`, `foods`, `food_log`, `job_runs`.

**Strava (#344):** `foods` je vlastní databáze potravin a jídel s hodnotami na 100 g jako na evropském štítku (kcal, bílkoviny, sacharidy, z toho cukry, tuky, z toho nasycené, vláknina, sůl), čárovým kódem, hmotností balení, obvyklými porcemi (`portions_json`) a u receptur složením (`ingredients_json`; hodnoty se spočítají ze surovin, hmotnost hotového jídla zohlední odpar). `source` = `own`, `label` nebo id modulu databáze, odkud se potravina převzala (převzatá se podle zdroje a id nebo čárového kódu nezdvojí). `food_log` = zápisy jídel (den, čas, jídlo dne `breakfast` / `lunch` / `dinner` / `snack`, gramy nebo porce); název a hodnoty pro zapsané gramy se ukládají i do zápisu, takže úprava potraviny historii nepřepíše.

- Každý záznam má `athlete_id` a `source` (modul nebo `manual`); `id` = `{source}:{external_id}`,
  takže dva zdroje se nepřepisují. Zápis s neznámým sloupcem nebo prázdným klíčem se odmítne.
- Stejný běh z více zdrojů se při zobrazení spáruje (start do 2 min, délka ±10 %) a ukáže se ze zdroje
  s nejvyšší důvěrou; u zdraví se bere jeden zdroj na den.
- Verze schémat jsou v `_meta.json`. Při startu se spustí migrace; data z doby před kanonickým modelem
  (`activities.parquet` s číselným id, `wellness.parquet`) se převedou a původní soubory zůstanou jako
  `*.v0.parquet`. Data z novější verze Peaky starší verze odmítne otevřít.

Analytika (týdenní a měsíční objem) jsou lazy dotazy v Polars (`group_by`, `agg`, `sort`).

## Moduly

Modul implementuje trait `peaka_core::module::Module` (manifest, kontrola konfigurace, routy s JSON daty
pro webovou aplikaci, karty na přehled, data k detailu aktivity, joby, reakce na události)
a zaregistruje se ve funkci `modules()` v `crates/peaka-app/src/main.rs`. Zapíná a vypíná se za běhu
na stránce Moduly; stav a netajná nastavení se ukládají do `data/settings.json`. Tajné hodnoty
(klíče) jdou z env, nebo je zadá sportovec ve webu (#187, uloží se do `module-secrets/secrets.json` s právy 0600);
env má přednost a web u nich ukáže jen konec nebo „nastaveno z .env“. Vypnutý modul nemá menu, karty
ani routy, jeho data zůstanou. Podrobně BLUEPRINT.md kap. 4.

| Modul | Co dělá |
|---|---|
| `garmin-bridge` | joby „aktivity“ (včetně VO2max), „zdravi“, „detaily“ (kola a časové řady pro grafy a mapu; hned po importu nových aktivit a pak postupně celá historie, 20 aktivit za běh, nejnovější první), „predikce“ (závodní časy do profilu, při změně) „hodinky“ (převedené tréninky z plánu od zítřka na 13 dní do kalendáře Garminu a do hodinek, s cíli tempa a tepu podle zón; značka `#r` v popisu hlídá duplicity, tréninky od n8n převezme, nic nemaže; výchozí režim `nasucho` nic nezapíše, viz `GARMIN_PUSH`) a „kalendar“ (tréninky naplánované v kalendáři Garminu na týden zpět a šest týdnů dopředu, v Kalendáři u dne s ikonou hodinek; trénink z plánu na příští dva týdny, který v hodinkách chybí, se zvýrazní) přes Garmin most; ve výchozím stavu zapnutý |
| `sheet` | import tabulky trenérky (#19): plán po dnech, tempa a PB z dotazníku, závody a blokace z Poznámek, měsíční platby. Ve sloupci skutečnost (i v plánu) Peaka pozná přesun („přesun na sobotu“ jde na nejbližší sobotu: v témže týdnu, nebo příští, je-li blíž) a zápisy, které nejsou tréninkem (#301): nemoc, zranění, fyzioterapie, masáž či lékař ve skutečnosti znamenají *vynecháno*, ne hotovo; v plánu jde o blokaci dne (nepočítá se do plánu ani splnění, nepáruje se s aktivitou, nepřevádí se do hodinek). Tabulku buď čte Peaka sama přes Google Sheets API (#250: servisní účet, klíč v souboru z env `GOOGLE_SERVICE_ACCOUNT_FILE`, JWT RS256 přes `ring`, rozsah `spreadsheets.readonly`; ID tabulky v nastavení `spreadsheet_id` / `SHEET_SPREADSHEET_ID`; stahuje jen známé listy; job `nacist` každou hodinu a `POST /m/sheet/nacist`, stav `GET /m/sheet/prime`), nebo ji posílá n8n na `POST /m/sheet/import` (token `sheet:write`, přijímá i surovou odpověď Google Sheets API `values:batchGet`). Obě cesty jdou stejným importem, souhrn ukazuje, odkud data přišla. Co z tabulky zmizí, zmizí i z Peaky; úpravy plánu v aplikaci Peaka (vazba na aktivitu, stav, RPE) zůstávají. Sloupce A:B dotazníku (osobní a zdravotní údaje) se nečtou. Ukázka: `dev/sheet_sample.json` |
| `progress` | vývoj výkonnosti (#24): stránka Výkonnost a karta na přehledu. Predikce časů z Garminu (5 km až maraton, s historií a změnou za 3 měsíce) vedle osobních rekordů a temp z dotazníku trenérky, VO2max z běhů, tempo běhů v aerobním pásmu tepu (Z2 z laktátového testu platného v den běhu, bez testu 70–80 % maxima) po měsících, měsíční objem, počet běhů od 15 km a nejdelší běh. Jen čte, oprávnění `progress:read`. |
| `costs` | náklady na trénink (#26): stránka Náklady se součty za rok a po měsících podle kategorií (graf a tabulka, srovnání s loňskem, nezaplacené platby podle tabulky) a karta na přehledu. Čte `expenses` (platby z modulu `sheet`); vybavení, startovné, cestovné a další výdaje jde zapsat ručně (zdroj `costs`, smazat jde jen ty). Měna součtů a ručního zápisu je nastavení modulu `currency` (kód ISO 4217, výchozí `CZK`, #225); výdaje v jiné měně se nesčítají, jen spočítají, bez převodních kurzů. Oprávnění `costs:read`, `costs:write`. |
| `readiness` | zátěž a regenerace (#25): stránka Regenerace a karta na přehledu. Poměr akutní (7 dní) a chronické (28 dní) zátěže z TRIMP (průměrný tep, klidový tep z denního zdraví, maximální z laktátového testu platného v den aktivity, jinak z profilu nebo naměřený), HRV, klidový tep a spánek za 7 dní proti 28dennímu základu, grafy za 42 dní (zátěž, poměr, HRV, klidový tep, body battery), plán na dnešek a zítřek a krátké doporučení. Jen čte, oprávnění `readiness:read`. |
| `energy` | denní energetický výdej (#342): `GET /api/v1/m/energy/data?days=28` vrací po dnech čísla z Garminu (celkové, aktivní, bazální kcal, hodiny nošení) a vlastní odhad Peaky. Odhad Peaky: BMR Katch-McArdle z hmotnosti bez tuku (modul Tělo), jinak Mifflin-St Jeor z profilu, jinak Garmin; běh čistě podle váhy a vzdálenosti (1 kcal/kg/km) a stoupání (~0,0094 kcal/kg/m); ostatní tréninky a pohyb mimo trénink z aktivních kalorií Garminu se srážkou `ENERGY_ACTIVE_CORRECTION` (výchozí 15 %, hodinky aktivní kalorie spíš nadhodnocují); termický efekt jídla 10 %. Průměry jen ze dní s hodinkami aspoň 20 h (`worn_s`); minulý den bez souhrnu Garminu dostane pohyb mimo trénink z běžného dne (`neat_estimated`). Předpověď na 7 dní (#343, `forecast`): BMR + medián pohybu mimo trénink za 28 dní (zvlášť všední dny a víkend) + plánované tréninky z kalendáře jádra — běh podle km převedeného tréninku nebo textu plánu (minuty v textu přes obvyklé tempo), bez km typický běh; ostatní sporty podle minut a kcal/min z podobných aktivit za 90 dní, bez historie podle MET. `today` = očekávaný výdej za celý dnešek stejným výpočtem (plánované tréninky dneška), cíl v Jídelníčku. Cíl a doporučený příjem (#352): `GET /api/v1/m/energy/cil?date=` → `{goal, split, burn, forecast, minutes, load, weight_kg, needs_weight, target, plan}`; `target` jen se zvoleným cílem a známou váhou (poslední vážení, jinak váha z profilu; bez ní `needs_weight` a web nabídne zadání) (`goal`: `maintain`, `lose_mild` −10 %, `lose` −20 %, `gain` +10 % proti výdeji dne; deficit se v den s tréninkem aspoň 90 min půlí). Živiny: sacharidy v g/kg podle minut tréninku dne (hotové aktivity + zbývající plán; klid 3,5, do 45 min 4,5, do 75 min 6, do 2 h 7, do 3 h 8, víc 9 g/kg), bílkoviny 1,7 g/kg (hubnutí a nabírání 2,0), tuky zbytek, aspoň 20 % kcal (jinak se uberou sacharidy). `target.meals` = cíl rozdělený do jídel podle `split` (výchozí 25/35/30/10 %). Cílová váha (#391, `goal = weight`): `plan = {target_kg, now_kg, direction (lose | gain | reached), left_kg, pace, weekly_kg, weekly_pct, daily_kcal, eta, target_date, too_fast, earliest, trend_weekly_kg}`; výchozí váha = průměr vážení za 7 dní, tempo `gentle` / `moderate` / `fast` = 0,5 / 0,75 / 1 % váhy týdně při hubnutí (0,25 / 0,35 / 0,5 % při nabírání), s termínem tempo z termínu, nad 1 % (0,5 %) `too_fast` a `earliest` = nejbližší reálný termín; denní rozdíl = tempo × 7 700 kcal / 7, v cíli dne nejvýš −25 % (+15 %) výdeje a v den s tréninkem od 90 min poloviční deficit; `trend_weekly_kg` = sklon vážení za 28 dní (aspoň 3 vážení přes 10 dní). `PUT /api/v1/m/energy/cil {goal, split, kg, target_kg, target_date, pace}` uloží do nastavení modulu (`goal`, `meal_split`, `target_kg` 30–250, `target_date` v budoucnu nebo prázdné, `pace`; `weight` bez cílové váhy 400), `kg` jako dnešní ruční vážení do tabulky vah jádra (potřebuje `food:write`). Obrazovka `/app/m/energy`. |
| `race-prep` | příprava na závody (#23): stránka Příprava (nejbližší závod je i na přehledu). U nadcházejících závodů odpočet, cílové tempo z cílového času, tempo z dotazníku trenérky, km po týdnech a nejdelší běh za posledních 8 týdnů (v % vzdálenosti závodu), zbývající tréninky z plánu; u proběhlých výsledek (běh ze dne závodu) proti cíli. **Detail závodu** (`/app/zavody/{id}`, API `GET /m/race-prep/zavod/{id}`, #252), viz Rozbor závodu níž. Jen čte (`races`, aktivity, kola, plán, profil, zdraví), oprávnění `race-prep:read`. |
| `plan-parser` | převod plánu na tréninky (#29): běžecké zápisy trenérky (`R2km, prot., ABC 5min, 2x rov., intervaly: 6x1km (@5:45) s p-2min, V2km`, fartlek, střídavý běh, kopce, volný běh…) převede bez AI na kroky s délkou a tempem do tabulky `workouts`; v Kalendáři je v detailu tréninku náhled kroků, co nejde převést jednoznačně, je „ke kontrole“ s důvodem. Pravidla jako dosavadní převod v n8n (dolní hodnota rozsahu, `6:45+`, `cca 7:00`, dopočet fartleku). Běží po každé změně plánu a jednou za hodinu, plán od týdne zpět. Na vlastních zápisech mimo git: `PLAN_TEXTS=soubor cargo test -p peaka-mod-plan-parser zapisy -- --ignored --nocapture` |
| `fit-import` | import souboru (#31): stránka Import souboru, nahrání jednoho nebo víc souborů `.fit` (z hodinek: souhrn, časová řada, kola) nebo `.gpx` (trasa s časem: vzdálenost a převýšení se dopočítají, tep a kadence z rozšíření Garminu). Id aktivity je z otisku souboru, takže stejný soubor podruhé nic nezdvojí; stejná aktivita z Garminu se v přehledech ukáže jednou podle pořadí důvěry. Seznam nahraných aktivit s mazáním (jen těch ze souboru). Oprávnění `fit-import:read` / `fit-import:write`, soubor nejvýš 30 MB. |
| `plan-ai` | převod plánu přes AI (#30): běhy, které `plan-parser` nepřevedl („ke kontrole“), převede OpenAI (Chat Completions s vynuceným JSON schématem, prompt a pravidla jako dosavadní převod v n8n). Výstup modelu projde kontrolou (meze délek a temp, každé tempo z textu musí být cílem kroku), jinak zůstane ke kontrole s důvodem. **Bez klíče nic nedělá:** klíč k OpenAI si uživatel zadá na stránce AI převod, Peaka ho ověří a uloží k jeho účtu do `data/auth/secrets.json` (práva 0600); z env ani `.env` se nebere a zpátky se ukazuje jen konec. Do modelu jde jen text plánu. Stejný text se znovu neposílá, nejvýš 20 volání za běh. Kalendář i odeslání do hodinek berou převedený trénink místo „ke kontrole“. Model v nastavení modulu (`OPENAI_MODEL`, výchozí `gpt-4o`). Oprávnění `plan-ai:read` / `plan-ai:write`. |
| `ai-analysis` | AI rozbor tréninku (#249): jednou týdně (job `rozbor` po 6 h, rozbor nejvýš jednou za 7 dní) nebo tlačítkem „Analyzovat teď“ pošle modelu **souhrn** posledních 6 týdnů (`summary.rs`: týdenní objem, ACWR, HRV, klidový tep, spánek, check-in, RPE, plnění plánu za 14 dní, text plánu na 7 dní zkrácený na 160 znaků, nejbližší závod bez názvu, profil bez jména). Surová data, jméno, poloha, názvy aktivit, poznámky ani název závodu do modelu nejdou; přesně odeslaný JSON se uloží k rozboru a jde zobrazit, stejně jako náhled toho, co by se poslalo teď. API kompatibilní s OpenAI (`/models`, `/chat/completions` s vynuceným JSON schématem, u starších serverů jednou `json_object`), takže funguje OpenAI i Ollama na NASu (bez klíče). Adresu, model a klíč si zadá uživatel ve webu, uloží se k němu do `data/auth/secrets.json` (z env se nebere); klíč se nikdy nepošle na jinou adresu, než pro kterou byl zadaný. Výstup modelu je nedůvěryhodný: `llm::check` ořízne délky a počty a povolí jen známé hodnoty, web ho vypíše jako text a nic se podle něj nemění. Uloží se do tabulky `insights` (jeden za den), karta na Přehledu a v Regeneraci. Oprávnění `ai-analysis:read` / `ai-analysis:write`. Falešný server modelu je v `dev/mock_garmin.py` (`http://127.0.0.1:8000/llm/v1`, model `mock`). **Rozbor jednoho tréninku** (#316): v detailu aktivity tlačítkem; `POST /m/ai-analysis/aktivita/{id}` spočítá souhrn tréninku proti podobným za 12 týdnů (`activity.rs`: intervaly se stejnou stavbou, hlavní série úseků podobné délky, počet ±2 a délka ±25 %; souvislé běhy s vzdáleností ±25 %), tedy tempo, tep, efektivitu (m na úder), rozjezd tepu v druhé půlce, vyrovnanost úseků, RPE (zápis v aplikaci, jinak sebehodnocení z hodinek), zápis běžce z „Jak to šlo“ (#325: zdravotní potíže, kde bolí, proč byl trénink zkrácený nebo upravený, pocit z hodinek a poznámka max. 600 znaků; pocity a RPE z tabulky trenéra se neposílají), plán toho dne s plánovanou vzdáleností vyčtenou z textu a porovnáním `distance_vs_plan`, zdraví toho dne a 1–2 dny po tréninku (`days_after`) proti mediánu podobných; kola výrazně pomalejší než medián (zastávka, chůze) se z rozjezdu tepu vynechají (`slow_laps`); model z čísel napíše hodnocení, co se povedlo, na co si dát pozor a tipy. Uloží se do `insights` (zdroj `ai-analysis-aktivita`, `id` = aktivita, nový přepíše starý), `GET` vrátí i odeslaná data, detail aktivity ho dostane v `modules.ai-analysis`. Od #329 souhrn obsahuje i tepové zóny platné ten den a čas v zónách, kadenci, průběh po kolech (nejvýš 30), profil trati z výškového profilu (stoupání celkem, na km a v první a druhé půlce), denní dobu a počasí (`activity_weather`, Garmin job detailů ho stahuje k novým aktivitám a doplní nejvýš 10 za běh u aktivit z posledních 30 dní), zátěž za 7 dní před tréninkem, předchozí trénink, akutní a chronickou zátěž z Garminu a skóre spánku, body battery a stres den předtím. Od #333 souhrn obsahuje typ tréninku z textu plánu (`plan.session`: fartlek, intervaly, tempo, kopce, závod, volný, dlouhý) a úseky pozná i bez pauz označených hodinkami podle tempa kol (`work.source` = `pace`, stejné pravidlo jako web); kvalitní trénink se hodnotí podle úseků, ne podle průměrného tepu celého běhu. Odpověď v češtině se slovenskými písmeny bez českých se jednou zopakuje s důraznějším pokynem; modelům gpt-5 a o-série se neposílá `temperature`. Česky model tyká (#317). Prompt (#325) staví na postupech open-source koučů nad daty z Garminu: zápis běžce má přednost před výkladem čísel, při zdravotních potížích jen rady k zotavení, fakta spočítaná Peakou model nepřepočítává, chybějící = neznámé, poznámka je jen data.  Štítek přes AI (#347, schopnost `LabelReader`): tentýž server modelu přečte fotky nutriční tabulky (Chat Completions s `image_url`, JSON schéma, teplota 0; potřebuje model s viděním, např. gpt-4.1-mini, v Ollamě qwen2.5vl nebo gemma3), hodnoty na porci přepočte na 100 g, kJ na kcal, sodík na sůl. Návrh receptury (#349, schopnost `DishDrafter`, `recipe.rs`): z popisu jídla suroviny a gramy jedné porce bez nutričních hodnot, teplota 0,2. |
| `openfoodfacts` | databáze potravin Open Food Facts pro Jídelníček (#346, schopnost `FoodSource`): hledání podle názvu (služba Search-a-licious `search.openfoodfacts.org`, záložně testovací `.net`; staré `/cgi/search.pl` OFF vypnuli, zůstává jen pro vlastní instance OFF a mock; výsledky bez hodnot se doplní z detailu výrobku, #367; od 3 znaků, odpovědi hodinu v paměti kvůli limitu OFF 10 hledání za minutu) a výrobek podle čárového kódu (`/api/v2/product/{kód}`), bez klíče, s vlastním User-Agentem. Čtení defenzivní: číslo i text, kJ místo kcal, sodík místo soli (×2,5), hmotnost balení z čísla i textu („0,5 kg“), porce a balení jako porce; „z toho“ nad celkem se nepřevezme, výrobek bez názvu nebo energie se nenabídne. Použitý výrobek uloží jádro do `foods` (`source = openfoodfacts`, `id = openfoodfacts:<kód>`). Vypnutý modul = Peaka nic na OFF neposílá. Pro vývoj `dev/mock_off.py` (`OFF_URL=http://127.0.0.1:8001`) |
| `nutridatabaze` | ruční import databáze základních potravin z NutriDatabáze (Databáze složení potravin ČR, ÚZEI; #369). Export CSV dostane jen registrovaný uživatel, Peaka ho proto nestahuje ani nepřibaluje: nahraje se na stránce Import NutriDatabáze (odkaz z Jídelníčku) přes `POST /m/nutridatabaze/import` (do 10 MB), přehled `GET /m/nutridatabaze/data`. Čtení: středník, Windows-1250 i UTF-8, desetinná čárka i tečka, `-` = neznámé, sloupce podle kódů EuroFIR (`OrigFdCd`, `OrigFdNm`, `ENERC [kJ]`/`[kcal]`, `FAT`, `FASAT`, `CHO`, `SUGAR`, `FIBT`, `PROT`, `NACL`, `NA`); sacharidy = využitelné (`CHO`) jako na štítku, sůl z `NACL`, jinak ze sodíku; hodnoty na 100 g jedlého podílu. Uloží se jedním zápisem (`food::save_many`) se zdrojem `nutridatabaze` a kódem potraviny, opakovaný import aktualizuje; chybné řádky se přeskočí s důvodem. Data do repozitáře nepatří (testy jen se syntetickými řádky) |
| `usda` | databáze potravin USDA FoodData Central pro Jídelníček (#348, schopnost `FoodSource`, výchozí vypnutý): hledání podle názvu (`POST {USDA_URL}/v1/foods/search`, od 3 znaků, 20 výsledků, odpovědi hodinu v paměti kvůli limitu 1 000 dotazů za hodinu). Data volné dílo (CC0), názvy anglicky; výchozí druhy dat Foundation, SR Legacy a Survey (FNDDS) (suroviny a běžná jídla, bez amerických značkových výrobků). Klíč z api.data.gov zdarma, jen přes env `USDA_API_KEY` nebo tajné úložiště, posílá se v hlavičce `X-Api-Key`. Převod: energie v kcal (jinak Atwater, jinak kJ/4,184), sacharidy využitelné jako na štítku (součtem, jinak „by difference“ minus vláknina), sůl ze sodíku (mg × 2,5 / 1000), „z toho“ nad celkem se nepřevezme; míry (`foodMeasures`/`foodPortions`, „1 cup“) jako porce, nejvýš 3. Čtení defenzivní (ploché hodnoty z hledání i vnořené z detailu). Použitá potravina se uloží do `foods` (`source = usda`, `id = usda:<fdcId>`). Pro vývoj `dev/mock_usda.py` (`USDA_URL=http://127.0.0.1:8002`) |
| `activity-map` | mapa trasy v detailu aktivity (Leaflet přibalený v modulu). Podklady OpenStreetMap stahuje Peaka přes `/m/activity-map/dlazdice/…` a drží je 30 dní v `data/cache/activity-map/`, prohlížeč s OSM nemluví. Funguje kdekoli na světě, stáhnou se jen dlaždice míst, kde jsi běžel. Ve výchozím stavu zapnutý; vypnout jde na stránce Moduly (pak Peaka nic na OSM neposílá). Volitelně Mapy.com (`MAP_PROVIDER=seznam`, #58); Google (#59) připravujeme |

Moduly se do binárky kompilují jako cargo features aplikace (`mod-garmin-bridge`, `mod-activity-map`, `mod-sheet`…, všechny výchozí).
`cargo build -p peaka-app --no-default-features` sestaví samotné jádro. Modul závisí jen na
`peaka-core`, nikdy na jiném modulu; hlídá to `scripts/check-modules.sh` v CI.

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
| `GET /api/v1/me` | JSON: přihlášený uživatel, role, CSRF token pro zápisy, co smí (synchronizace, uživatelé, tokeny), adresa profilové fotky a verze aplikace (#279) |
| `GET /api/v1/widget` | malý JSON pro widget na ploše telefonu (#257, oprávnění `widget:read`): dnešní a zítřejší trénink (kroky ve zkratce, stav v hodinkách, napárovaná aktivita), týden, regenerace (HRV, klidový tep, spánek), karty modulů, nejbližší závod a poslední aktivita; texty v jazyce účtu, čísla naformátovaná. Viz *Widget na ploše* |
| `GET /api/v1/prehled` | JSON přehledu (oprávnění `activities:read`): týden plán proti skutečnosti s napárovanými aktivitami, čas v pohybu proti minulému týdnu, km po týdnech za rok (i týdny bez běhu), HRV / klidový tep / spánek (poslední hodnota, průměr 7 a 28 dní), nejbližší závod, poslední aktivity a karty modulů |
| `GET /api/v1/aktivity` | JSON seznamu aktivit (oprávnění `activities:read`), od nejnovější po 30: filtr `typ` (`beh`, `kolo`, `plavani`, `chuze`, `posilovani`, `jine`), `q` (název), `od` / `do` (datum), `strana`; součty za celý filtr |
| `POST /api/v1/aktivity`, `DELETE /api/v1/aktivity/{id}` | ruční zápis aktivity (`source = manual`) a smazání ručně zapsané (`activities:write`, JSON) |
| `PUT /api/v1/aktivity/{id}/pocit` | „Jak to šlo“ (#248, #325): `{rpe, feeling, health: [stomach, ill, pain, fatigue, other], pain_where, changed: health\|time\|weather\|motivation\|other}`, vše prázdné = smazat (`activities:write`). Bez RPE u aktivity platí sebehodnocení z hodinek (`activities.garmin_rpe`, `garmin_feel` z Garminu `directWorkoutRpe` / `directWorkoutFeel`). |
| `GET /api/v1/aktivity/{id}` | JSON detailu aktivity: souhrn, položka plánu, kola, tepové zóny, časové řady zúžené na nejvýš 1200 bodů (tempo vyhlazené přes 30 s) a data modulů (`modules`, např. dlaždice mapy) |
| `GET /api/v1/kalendar?mesic=YYYY-MM` | JSON kalendáře (oprávnění `plan:read`): měsíc po týdnech, v každém dni položky plánu se stavem (splněno, bez aktivity, vynecháno, volno), aktivity, závody a blokace; souhrn km a splněných tréninků za týden i měsíc |
| `POST /api/v1/plan`, `POST` / `DELETE /api/v1/plan/{id}` | zápis, úprava (jen poslaná pole; u importovaných položek jen stav, RPE, pocity a vazba na aktivitu) a smazání ruční položky plánu (`plan:write`, JSON) |
| `POST /api/v1/plan/{id}/presun` | přesun tréninku na jiný den (přetažení v kalendáři, #251): `{"date"}`; z jakéhokoli dne na jakýkoli den, i v minulosti; jen hotový trénink (stav hotovo nebo propojená aktivita) přesunout nejde (#288). U položky z importu si Peaka pamatuje původní den (`plan_entries.moved_from`), takže další import tabulky přesun nevrátí; když trenér v tabulce den nebo text změní, platí tabulka. Hned spustí job „Tréninky z plánu do hodinek“ (podle `GARMIN_PUSH`, nasucho jen ukáže, co by udělal). Vrací `from` (pro **Zpět**) a `block`, když cílový den spadá do blokace (`plan:write`) |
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
| `GET /api/v1/tokeny-opravneni` | známá oprávnění pro tokeny (jádro, moduly, `ingest:<tabulka>`) s popisem a příznakem, jestli je smí role přihlášeného dát (`tokens:manage`) |
| `GET /api/v1/audit` | posledních 300 událostí auditu (`users:manage`) |
| `GET /api/v1/jidlo/hledat?q=&limit=&external=` | hledání potravin (#344, `food:read`): `own` = vlastní databáze (slova bez diakritiky v názvu nebo značce, čárový kód přesně, nejčastěji zapisované napřed; prázdný dotaz = naposledy zapsané), `external` = výsledky zapnutých modulů se schopností `FoodSource` (od 3 znaků, nejvýš 8 s na modul), bez těch, co už jsou ve vlastní databázi |
| `GET /api/v1/jidlo/kod/{kód}` | potravina podle čárového kódu: vlastní databáze, jinak moduly (nalezená se uloží), jinak 404 |
| `POST /api/v1/jidlo/potraviny`, `GET` / `PUT` / `DELETE /api/v1/jidlo/potraviny/{id}` | potravina nebo receptura (`kind = recipe`, `ingredients: [{food_id, g}]`, u receptury i `variants: [{name, ingredients}]`, #349; vlastní `gi`). Při čtení jádro dopočítá `gi_est` a `gl` (odhad glykemické nálože na 100 g, viz katalog hotovek) a u variant `g`, hodnoty na 100 g a `gl`; odpověď `{food, warnings}` s rozpory hodnot (energie proti makroživinám, cukry nad sacharidy, nasycené nad tuky) (`food:read` / `food:write`) |
| `GET /api/v1/jidlo/den/{datum}` | zápisy dne po jídlech se součty |
| (web) čtečka čárových kódů | Jídelníček → Přidat → ikona kódu (#346): nativní `BarcodeDetector` (Android), jinak zxing-wasm (iPhone, Firefox; wasm ~1 MB servíruje Peaka z `web/dist/assets`, načte se až při prvním použití). Obraz z kamery neopouští prohlížeč. Kamera chce HTTPS (nebo localhost); jinak jde kód opsat. Kód hledá `GET /api/v1/jidlo/kod/{kód}`, nenalezený otevře novou potravinu s kódem |
| `GET` / `POST /api/v1/jidlo/stitek` | štítek přes AI (#347): `GET` = `{available}` (zapnutý modul se schopností `LabelReader`, u AI rozboru nastavený server modelu přihlášeného uživatele); `POST {images: [data URL], barcode}` = 1–2 fotky (tabulka, přední strana; JPEG/PNG/WebP do 3 MB, web je předem zmenší na 1600 px a tím zahodí EXIF) → `{food, energy_kj, warnings: [{message, fields}]}`. Nic neukládá, fotky se nikam neukládají; kontroly v jádře: energie proti makroživinám, kJ/kcal ≈ 4,184, cukry ≤ sacharidy, nasycené ≤ tuky, nepřečtené hlavní hodnoty. Uloží se až potvrzená potravina (`source = label`) (`food:write`) |
| `POST /api/v1/jidlo/den/{datum}/kopirovat` | „jako včera“ (#345): `{from, meal}` zkopíruje zápisy jiného dne (jedno jídlo, bez `meal` celý den) s hodnotami, jak byly zapsané (`food:write`) |
| `POST /api/v1/jidlo/zapisy`, `PUT` / `DELETE /api/v1/jidlo/zapisy/{id}` | zápis jídla `{date, time, meal, food_id, grams}` nebo s porcí `{portion, count}`, nebo s variantou jídla `{variant, count}` (celá porce varianty, #349); zápis nese `gl` (odhad glykemické nálože zapsaného množství), jídlo dne a den součet známých odhadů (`food:write`) |
| `GET /api/v1/jidlo/hotovky`, `GET /api/v1/jidlo/hotovky/{id}/navrh`, `POST /api/v1/jidlo/hotovky` | katalog hotových jídel (#349, `dishes.rs`): šablony typických českých porcí (suroviny a gramy, varianty jako gramy ke každé surovině); hodnoty nejsou v šabloně, počítají se ze surovin ve vlastní databázi. `navrh` = ke každé surovině až 5 kandidátů z vlastní databáze (jen potraviny, bez volání modulů), anglický název pro hledání v USDA; `POST {template, name, parts: [{food}], variants: [{name, g}]}` převezme vybrané výsledky z externích databází, uloží recepturu (`source = catalog`, `id = catalog:<šablona>`, porce = výchozí varianta) a opakované uložení ji přepíše. `GET` vrací i `ai` = jde navrhnout jídlo přes AI. Obrazovka `/app/jidlo/hotovky` |
| `POST /api/v1/jidlo/hotovky/navrh-ai` | jídlo, které v katalogu není (#349): `{text, images}` (popis do 300 znaků; s fotkou může být prázdný, bez ní aspoň 3 znaky; fotka jídla #350: 1–2 data URL JPEG/PNG/WebP do 3 MB, web je zmenší na 1600 px a tím zahodí EXIF, nikam se neukládají). U fotky model odhadne gramy z fotky, skryté tuky (olej, máslo, omáčka) uvede jako samostatné suroviny a vrátí nejvýš 3 otázky k ověření (`questions`); jídlo z katalogu přiřadí (`matched: {template, name, variant, saved}`, jádro pustí jen existující šablonu a variantu). Odpověď = stejný návrh jako u šablony (`template` prázdné). Složení navrhne modul se schopností `DishDrafter` (AI rozbor přes server modelu přihlášeného uživatele): suroviny s českým názvem, české dotazy do databáze, anglické názvy pro USDA, gramy jedné porce, nejvýš 3 varianty a ke každé surovině odhad hodnot na 100 g (#390: kcal, bílkoviny, sacharidy, tuky, vláknina). Odpověď modelu jádro ořízne (`dishes::check_ai`: nejvýš 20 surovin po 1–2000 g, 4 varianty); odhad hodnot pustí jen úplný, v rozsazích a s energií, která sedí na makroživiny (`dishes::ai_per100`, jinak ho zahodí). Surovina v návrhu pak nese `ai` (neuložená potravina `source = ai`, `external_id` z názvu a hodnot) a `prefer_ai` (předvybrat odhad: databáze nic nemá, nebo nejlepší shoda se energií liší o víc než 35 % a 40 kcal). Uložením jídla se použitý odhad uloží do `foods` jako potravina `ai:<id>`; stejný odhad se nezdvojí, jiný nepřepíše hodnoty v už uložených jídlech. Bez modelu 409, chyba modelu 502. Uložené jídlo z fotky nebo popisu web rovnou otevře k zápisu (`/app/jidlo?pridat=<id>&varianta=…`) (`food:write`) |
| glykemický index a nálož | `gi.rs` (#349): tabulka GI (glukóza = 100) podle mezinárodních tabulek (Atkinson a kol., Diabetes Care 2008), přiřazení podle názvu česky i anglicky; knedlík, mouka a strouhanka jako bílý chléb, bramborový knedlík jako vařené brambory (odhad). GL = využitelné sacharidy × GI / 100; u receptury ze surovin, jen když suroviny se známým GI pokrývají aspoň 70 % sacharidů (zbytek se dopočte jejich průměrným GI). Tabulky `foods` v2 (`gi`, `variants_json`) a `food_log` v2 (`gl`) |
| `GET /m/<modul>/data` | data stránky modulu pro webovou aplikaci (`readiness`, `progress`, `race-prep`, `costs`, `sheet`; oprávnění `<modul>:read`) |
| `POST /m/costs/data`, `DELETE /m/costs/data/{id}` | zápis a smazání ručního výdaje (`costs:write`, JSON) |
| `GET /api/v1/nav` | JSON: menu podle zapnutých modulů a oprávnění, skupiny `hlavni` / `analyza` / `stranka` (tlačítko na stránce `parent`) / `nastaveni` (#194), ikona `icon` (#199); `legacy` = položka modulu bez stránky ve webové aplikaci |

Webová aplikace (`/app`) je za přihlášením: relace z cookie, zápisy z ní nesou hlavičku `X-CSRF-Token`.

### Webová aplikace (`web/`)

Svelte 5 + Vite + TypeScript, bez serverového renderování: build je statický adresář, který servíruje jádro
(`PEAKA_WEB`). V Docker obrazu se staví v samostatné fázi, na NASu Node není potřeba. Vývoj:

```
cd web && npm ci
npm run dev          # http://localhost:5173/app/, API a přihlášení jdou na Peaku (PEAKA_URL, výchozí 127.0.0.1:8080)
npm run check        # typy a Svelte kontroly
npm run build        # web/dist, odkud ho Peaka servíruje (cargo run v kořeni repozitáře)
```

#### Překlady (#216)

Texty rozhraní jsou v souborech gettext `web/locale/<jazyk>.po`, zdrojovým jazykem je čeština (msgid = český text).
Při sestavení se `.po` převede na JSON (plugin ve `web/vite.config.ts`) a prohlížeč načte jen zvolený jazyk.

- V kódu: `t('Text')`, s hodnotou `t('Hotovo: {aktivita}', { aktivita })`, množné číslo
  `tn('{n} běh', '{n} běhy', n)` (třetí český tvar je v `cs.po`), stejný text v jiném významu `tc('kontext', 'Text')`.
  Text musí být pevný řetězec v uvozovkách. Data a čísla přes `locale()` (`web/src/lib/i18n.svelte.ts`) a `lib/format.ts`.
- Texty, které posílá server (názvy a popisy modulů, menu, role, oprávnění, kategorie…), se v Rustu označí
  `peaka_core::tr!("Text")` (nebo `tr!("kontext", "Text")`); makro vrací český text beze změny, API se tedy nemění.
  `npm run i18n` je vytáhne z `crates/` a `modules/` do stejných `.po` a web je zobrazí přes `ts(text)` (#220).
- Zprávy s hodnotami (výsledky jobů, chyby API, rady, zdroje zón…) se píšou `trf!("dny zdraví: {ok}, chyb: {failed}")`
  (`format!` s pevnou šablonou, jen pojmenované parametry). Server posílá hotovou českou větu; `ts()` ve webu pozná
  šablonu, vytáhne hodnoty (i ty se překládají) a dosadí je do překladu, takže API ani uložené zprávy se nemění.
  Zprávu složenou z částí odděluj `; ` (každá část se přeloží zvlášť). Dva parametry hned za sebou nejdou.
- Přihlášení, první spuštění a odepřený přístup skládá server (`crates/peaka-core/src/i18n.rs`) z týchž `.po`
  (vložené při sestavení). Jazyk: cookie `peaka-lang` (nastavuje ji web), jinak `Accept-Language`.
- `npm run i18n` vytáhne texty z kódu do `messages.pot` a doplní je do všech `.po`. Pak doplň překlady
  (Poedit, Weblate nebo ručně). `cs.po` potřebuje jen plurály, ostatní jazyky všechno.
- `npm run check` (i v CI) selže, když `.po` nesedí s kódem, překlad chybí nebo má jiné zástupné hodnoty `{…}`.
- Jazyk volí uživatel v Nastavení → Účet (uloží se u účtu, `POST /api/v1/ucet/jazyk`), jinak podle prohlížeče
  (jen jazyky označené `complete` v `LANGS`).
- Nový jazyk: položka v `LANGS` (`web/src/lib/i18n.svelte.ts` a `web/scripts/i18n.mjs`, s plurálovým pravidlem),
  `auth::LANGS` a `CATALOGS` v `crates/peaka-core/src/i18n.rs`, `npm run i18n` a přeložit `locale/<jazyk>.po`;
  `complete: true` až je přeložené všechno (#221).
- Hodnota karty modulu na Přehledu (`Card::value`) je desetinné číslo s tečkou, web ho naformátuje podle jazyka.

Systém vzhledu (tokeny v `web/src/app.css`, komponenty ve `web/src/lib/ui/`, stránka Nastavení → Vzhled) popisuje
[DESIGN.md](DESIGN.md) (#236). Písma Inter a Space Grotesk
jsou součástí buildu, aplikace nic nestahuje z cizích serverů.

#### Instalace na plochu a offline (#256)

- `web/public/manifest.webmanifest`, ikony v `web/public/icons/` (generuje `node scripts/icons.cjs` z loga),
  `apple-touch-icon` a `theme-color` podle vzhledu v `index.html` / `lib/theme.svelte.ts`.
- Manifest, ikony, `favicon.svg` a `sw.js` jsou jediné soubory pod `/app/` bez přihlášení (`auth::public_asset`):
  prohlížeč je stahuje bez cookie a nic osobního neobsahují.
- Service worker `web/public/sw.js` (rozsah `/app/`): vždy se nejdřív ptá sítě. Ukládá obal aplikace (`index.html`,
  `assets/`) a poslední odpovědi `GET /api/v1/me`, `/nav`, `/prehled` a `/kalendar`; bez spojení vrátí uloženou kopii
  s hlavičkou `x-peaka-saved` (čas uložení) a web ukáže pruh „Bez spojení: data z …“ (`lib/offline.svelte.ts`).
  Nic jiného se neukládá (ostatní API, zápisy, přihlášení).
- Odhlášení smaže uložená data (`clearOfflineData`) a při přihlášení jiného uživatele nebo přepnutí sportovce
  se smažou také. Novou verzi service workeru přinese změna `VERSION` v `sw.js` (staré mezipaměti smaže).
- Instalaci na Androidu nabídne tlačítko v Účtu (`beforeinstallprompt`), na iOS jen ručně přes Sdílet → Přidat na
  plochu. Obojí potřebuje HTTPS (reverzní proxy nebo Tailscale); přes `http://` v domácí síti prohlížeč instalaci
  ani service worker nenabídne (výjimkou je `localhost`).

## Přístup

Celá aplikace je za přihlášením (BLUEPRINT.md kap. 6), veřejné jsou jen `/login`, `/prvni-spusteni` a `/health`.

- **První spuštění:** dokud neexistuje uživatel, web nabídne jen vytvoření správce, a to s jednorázovým
  kódem, který Peaka vypíše do logu kontejneru (`jednorázový kód: …`).
- **Role:** správce (vše), sportovec (vlastní data, synchronizace, čtení nastavení), trenér (čtení dat,
  zápis do plánu), jen čtení. Oprávnění `oblast:akce` kontroluje jedna vrstva pro všechny routy
  (`peaka_core::auth::required_permission`), routy modulů `/m/<id>/…` chtějí `<id>:read` / `<id>:write`.
- **Sportovci (více uživatelů):** každý účet vidí data jednoho sportovce, správce ho volí na stránce Uživatelé
  (u stávajícího účtu i při zakládání, „nový sportovec“ = prázdná data). Sportovec 1 má data v kořeni `data/`,
  další v `data/athletes/<číslo>/`: vlastní tabulky, nastavení modulů a joby. API token patří sportovci svého
  vlastníka. Konfiguraci z proměnných prostředí (`GARMIN_URL`, klíče…) dostává jen sportovec 1, Garmin dalších
  sportovců se zadá ve webu na stránce Moduly (adresa a API klíč mostu, tajné položky se ukládají do
  `<data sportovce>/module-secrets/secrets.json` s právy 0600), návod na druhý most je v [deploy/README.md](../deploy/README.md). Účty, relace, tokeny, osobní klíče a audit jsou společné v `data/auth/`.
- **Trenér a sportovci (#189):** trenér vyhledá sportovce podle jména účtu a pošle žádost o spolupráci, nebo naopak
  sportovec trenéra (stránka Účet). Platí až po schválení druhou stranou a kterákoli strana ji může ukončit.
  Trenér pak přepíná mezi svými sportovci v menu a u každého smí jen to, co dovoluje role trenér. Vazby jsou
  v `data/auth/links.json`, každá změna v auditu.
- **Profilová fotka (#246):** `PUT /api/v1/ucet/foto` (JPEG, PNG, WebP, max. 5 MB). Server ji ořízne na čtverec 256 px
  a znovu zakóduje jako JPEG, takže zmizí metadata (EXIF, poloha). Soubor je v `data/auth/avatars/`, servíruje ho jen
  přihlášeným `GET /api/v1/ucet/foto/{jméno}?v=…` (verze v adrese, dlouhá soukromá cache).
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
- **Ingest API** pro data, která Peaka sám nestahuje (plán z tabulky přes n8n, jiné hodinky, váha…):
  `POST /api/ingest/<tabulka>` s tokenem `ingest:<tabulka>` a tělem
  `{"source": "n8n-sheet", "rows": [{"external_id": "2026-01-05", "date": "2026-01-05", "text": "10 km volně"}]}`.
  Řádky se ověří proti schématu (neznámý sloupec, špatný typ, chybějící klíč nebo duplicita = 400 a nezapíše se nic),
  `athlete_id` a `id` (`source:external_id`) doplní jádro, opakované poslání stejné řádky přepíše. `source` nesmí být
  `manual` ani id modulu; `job_runs` přes ingest nejde; max. 5000 řádků. Odpověď `{"table", "source", "rows"}`, každý zápis v auditu.
- **Osobní klíče** (např. klíč k OpenAI, jeden na uživatele a sdílený moduly `plan-ai` a `ai-analysis`, #307): zadává je každý uživatel sám ve webu, uloží se k jeho
  účtu do `data/auth/secrets.json` (práva 0600, jen v datovém volume) a použijí se jen pro data jeho sportovce. Do webu se vracejí jen jejich konce, přes API
  token je spravovat nejde. Zálohu dat proto chraň stejně jako `data/auth/`.
- **Audit** (stránka Audit, správce): přihlášení i neúspěšná, změny účtů, rolí, tokenů a modulů, ruční
  spuštění jobů. Bez hesel, tokenů a dat; `data/auth/audit.jsonl`.
- **Obnova přístupu:** v terminálu kontejneru `peaka admin reset-password <jméno>` (vypíše nové heslo,
  zruší relace), `peaka admin disable-2fa <jméno>` (ztracený telefon), přehled účtů `peaka admin users`.

### Widget na ploše (#257)

`GET /api/v1/widget` dá jedním požadavkem vše, co widget ukazuje. Texty jsou přeložené a čísla naformátovaná,
widget nic nepočítá (tvar: `crates/peaka-core/src/widget.rs`, ukázka pro Scriptable: `dev/widget-scriptable.js`).

- **Přístup:** v Nastavení → Tokeny token jen s oprávněním `widget:read` (*jen souhrn pro widget*). Nic jiného
  neumí a jde kdykoli zrušit. Posílá se v `Authorization: Bearer …`; klient, který hlavičku neumí, může použít
  `?token=…`. To jde jen u tohoto endpointu, protože adresa s tokenem může skončit v historii nebo v logu proxy.
- **Mezipaměť:** `Cache-Control: private, max-age=600` a `ETag` (`If-None-Match` → 304). iOS stejně obnovuje
  widgety jednou za 15–60 minut.
- **CORS:** jen pro původy v `PEAKA_WIDGET_ORIGINS`, výchozí žádný. Nativní widgety (Scriptable, Zkratky,
  Android) CORS nepotřebují.
- **Dostupnost:** widget musí Peaku z telefonu vidět. Scriptable a Zkratky stahují data přímo z telefonu, takže stačí
  VPN (Tailscale) nebo reverzní proxy s HTTPS. Widgety v aplikaci Claude obnovuje iOS a dokumentace neříká, jestli data
  stahuje telefon, nebo servery Anthropicu. Počítej proto s tím, že pro ně může být potřeba veřejná adresa s HTTPS
  (reverzní proxy) a token `widget:read`.

## Konfigurace (proměnné prostředí)

| Proměnná | Výchozí | Význam |
|---|---|---|
| `PEAKA_WIDGET_ORIGINS` | – | původy (čárkami), kterým `GET /api/v1/widget` povolí CORS, např. `https://widget.example`; výchozí žádný (#257) |
| `PEAKA_DATA` | `./data` (v kontejneru `/data`) | složka s Parquet soubory |
| `GARMIN_URL` | `http://garmin-connect:8000` | adresa Garmin mostu (lze změnit i na stránce Moduly) |
| `MAP_PROVIDER` | `osm` | mapové podklady modulu activity-map: `osm`, nebo `seznam` (Mapy.com, potřebuje `MAPY_API_KEY`) |
| `COSTS_CURRENCY` | `CZK` | měna modulu Náklady (kód ISO 4217, např. `EUR`); nastavení z webu (Moduly) má přednost |
| `MAPY_API_KEY` | (prázdné) | API klíč Mapy.com (developer.mapy.com); tajná hodnota, jen přes env. Dlaždice jdou přes Peaku, prohlížeč klíč nevidí a na disk se neukládají |
| `MAPY_MAPSET` | `outdoor` | mapová sada Mapy.com: `outdoor` (turistická), `basic`, `winter`, `aerial` (letecká) |
| `OFF_URL` | `https://world.openfoodfacts.org` | adresa Open Food Facts pro modul openfoodfacts (#346), např. `https://cz.openfoodfacts.org` (české výrobky napřed) |
| `OFF_LANG` | `cs` | jazyk názvů výrobků z Open Food Facts |
| `OFF_SEARCH_URL` | – | vlastní adresa hledání podle názvu (Search-a-licious, #367); prázdné = služba OFF u veřejných adres, jinak staré `/cgi/search.pl` |
| `USDA_API_KEY` | – | klíč api.data.gov pro modul usda (#348, zdarma na fdc.nal.usda.gov/api-key-signup); tajná hodnota, jen přes env nebo tajné úložiště |
| `USDA_DATA_TYPES` | `Foundation,SR Legacy,Survey (FNDDS)` | druhy dat FoodData Central, ve kterých modul usda hledá (`Branded` = americké značkové výrobky) |
| `USDA_URL` | `https://api.nal.usda.gov/fdc` | adresa API FoodData Central (pro vývoj mock) |
| `MAP_TILE_URL` | `https://tile.openstreetmap.org/{z}/{x}/{y}.png` | adresa dlaždic OSM, např. vlastní dlaždicový server |
| `GARMIN_API_KEY` | (povinné) | sdílený klíč mostu, aspoň 32 znaků, v `.env` |
| `BIND` | `0.0.0.0:8080` | kde web poslouchá |
| `PEAKA_WEB` | `web/dist` (v kontejneru `/usr/share/peaka/web`) | sestavená webová aplikace servírovaná pod `/app` |
| `SYNC_FROM` | před rokem | odkud stáhnout historii při prvním běhu (lze změnit i na stránce Moduly) |
| `GARMIN_PUSH` | `nasucho` | tréninky z plánu do hodinek: `vypnuto`, `nasucho` (jen spočítá, co by poslal), `zapisovat` |
| `GARMIN_DEVICE_ID` | (prázdné) | hodinky pro odeslání; prázdné = jediné nebo hlavní zařízení |
| `SHEET_RACES` | `ne` | `ano` = brát závody i z listu Poznámky v tabulce; jinak jsou závody jen z Garmin Connect (jeden den = jeden závod) |
| `GARMINTOKENS` | `/data/tokens` | složka s Garmin tokenem (most) |

## Přihlášení a bezpečnost

- Heslo ani MFA kód nejsou v kódu, v proměnných ani v obrazech. Jednorázově je zadáváš ručně
  příkazem `login.py`, uloží se jen token do `data/tokens`.
- Most nemá publikovaný port, dosáhne na něj jen `core` a n8n přes síť `garmin-bridge`, a jen s klíčem.
- Web je za přihlášením (viz Přístup), přesto patří do domácí sítě, za VPN nebo za reverzní proxy s HTTPS.

## Spuštění

**Na NASu** z hotových obrazů (ghcr.io, amd64 i arm64): `deploy/docker-compose.yml` + `deploy/.env.example`.
Návod včetně Dockhandu a náhrady stávajícího kontejneru `garmin-connect`: [deploy/README.md](../deploy/README.md).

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
nativně na amd64 i arm64 runneru, publikuje je na `ghcr.io/tomaszmek/peaka-core` a
`ghcr.io/tomaszmek/peaka-garmin` (tagy `vX.Y.Z`, `latest`, krátký hash) a vytvoří tag a GitHub Release
s poznámkami. Chybějící poznámky k nové verzi workflow zastaví hned na začátku. Stačí `GITHUB_TOKEN`,
žádné tajné hodnoty.
Nový balíček na ghcr.io je soukromý: po prvním vydání ho v GitHubu přepni na veřejný
(Packages → balíček → Package settings → Change visibility).

## CI

`.github/workflows/test.yml` pouští na každý push testy mostu (`python -m unittest` v `services/garmin-bridge/`)
a `cargo test` + `cargo clippy` celého workspace, kontroly modularity, kontrolu a build webové aplikace
(`npm run check`, `npm run build` ve `web/`) a u PR zkušební sestavení obou obrazů.
`.github/workflows/docker.yml` publikuje obrazy při vydání (viz výše).

## Snímky obrazovky

`docs/screenshots/{en,cs}/` vytváří `dev/screenshots.sh [en|cs]` jen z vymyšlených dat: mock mostu v režimu `MOCK_DEMO=1`
(`MOCK_LANG=en` = anglické názvy aktivit a závodů)
(týdenní rytmus běhů, kolo, posilování) a ukázková tabulka trenérky z `dev/demo_sheet.py`, v dočasné složce.
Potřebuje sestavený web, Python s `fastapi` a `uvicorn` a Playwright pro Node (`NO_MAP=1`, když nejsou dostupné
dlaždice OpenStreetMap).

## Stav

Plán a další kroky jsou v [ROADMAP.md](ROADMAP.md), cílová architektura v [BLUEPRINT.md](BLUEPRINT.md).

## Rozbor závodu (#252)

Počítá modul `race-prep` (`modules/race-prep/src/analysis.rs`) k jednomu dni: u nadcházejícího závodu
k dnešku, u proběhlého ke dni před závodem (aby šla porovnat předpověď s výsledkem). API vrací čísla
a kódy, texty skládá web.

**Předpovědi:**

| Zdroj | Výpočet |
|---|---|
| Garmin | `pred_5k` … `pred_marathon` z profilu platné k danému dni. Jiná distance se přepočte Riegelem z nejbližší standardní. Trend je změna proti hodnotě před 4 týdny. |
| Vlastní výkony | Nejlepší výkon za 12 týdnů přepočtený Riegelem `T2 = T1 · (D2/D1)^e`. Exponent `e` je 1,06; na maraton z běhu kratšího než 30 km 1,07, protože čistý Riegel maraton podceňuje. Kandidáti jsou celé běhy a souvislé úseky z kol; každý musí mít aspoň čtvrtinu distance závodu, nejméně 3 km. |
| VO2max | Daniels a Gilbert: hledá se čas, při kterém `VO2(v) / %VO2max(t)` dá VO2max (VDOT). VO2max z Garminu bývá vyšší než VDOT ze závodů. |
| Trenérka | Tempo z dotazníku (`pace_t5` … `pace_tmar`); u rozsahu `m:ss-m:ss` se bere průměr. |

U maratonu se k Riegelovi i VDOT přičítá přirážka za objem pod 60 km týdně: 1,5 % za každých 10 km, nejvýš 10 %.
Vychází z toho, že objem tréninku je nejsilnější prediktor maratonského času (Vickers a Vertosick 2016).

**Rozsah a hodnocení cíle:**
- Optimisticky = nejrychlejší předpověď, realisticky = medián, rozptyl = (nejpomalejší − nejrychlejší) / medián.
- Rozptyl pod 3 % znamená, že se zdroje shodují; nad 7 % je odhad nejistý.
- Hodnocení cíle:
  - **na cestě:** cíl je nejvýš o 1 % rychlejší než realistický odhad;
  - **ambiciózní:** cíl je rychlejší, ale ještě v rozsahu do optimistického odhadu;
  - **zatím mimo dosah:** cíl je rychlejší i než optimistický odhad. Pak se navrhne upravený cíl rovný realistickému odhadu.

**Mezičasy:** po kilometru rovnoměrně, nebo jako negative split (první polovina o 1 % pomaleji, druhá o 1 % rychleji, celkový čas stejný).

**Připravenost** (8 týdnů do daného dne). Pásma pro distanci 5 km / 10 km / půlmaraton / maraton:

| Bod | Pásmo |
|---|---|
| Týdenní objem | 20–40 / 30–50 / 35–65 / 50–90 km. Kolísání mezi týdny nad 35 % znamená pozor. |
| Nejdelší běh | 8–15 / 12–18 / 18–24 / 30–36 km |
| Dlouhé běhy (od 80 % dolní hranice nejdelšího běhu) | aspoň 2 / 3 / 4 / 5 |
| Km v cílovém tempu ±3 % (z kol) | aspoň 8 / 12 / 20 / 30 km. Navíc počet tréninků s aspoň 2 km rychleji než cílové tempo + 3 %. |
| Plnění plánu | podíl hotových položek z minulých (hotové, vynechané, nesplněné); v pořádku od 80 % |
| ACWR | akutní / chronická zátěž z Garminu, jinak km za 7 dní proti průměru 4 týdnů; v pořádku 0,8–1,3 |
| Taper (do 21 dní před závodem) | pokles km za posledních 7 dní proti průměru týdnů 3–8 před závodem: 0–25 % (15–21 dní), 20–40 % (8–14 dní), 40–60 % (poslední týden) |
| HRV | průměr 7 dní proti 28 dnům předtím; v pořádku do −5 % |
| Klidový tep | stejně; v pořádku do +2 tepů |
| Spánek | průměr 7 nocí; v pořádku od 7 h |
| Běžecká tolerance (Garmin) | nárazová zátěž / snesitelná zátěž; v pořádku do 100 %. Ukládá ji job zdraví do profilu (`garmin.running_tolerance`). |

**Po závodě:** výsledek je běh ze dne závodu nejbližší vzdáleností. U každé předpovědi se ukáže odchylka v % a označí se nejpřesnější.

