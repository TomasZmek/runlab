# Formát Google tabulky od trenérky

Tabulka je trenérčina a se mnou je sdílená jen pro čtení. Listy čte n8n a posílá je modulu `sheet`
(`POST /m/sheet/import`, token `sheet:write`), který je převede do kanonických tabulek v `data/` (Parquet):
plán → `plan_entries`, dotazník → `profile`, poznámky → `races` a `calendar_blocks`, platby → `expenses`.
Listy `Info` a `VÝŽIVA` se neukládají. Do gitu nepatří žádné hodnoty z tabulky, jen tenhle popis struktury
(syntetická ukázka pro testy: `dev/sheet_sample.json`).

| List | K čemu je pro runlab |
|---|---|
| `Tréninkový plán RRRR` (jeden na rok) | plán po dnech → tréninky do hodinek, plán vs. skutečnost |
| `Dotazník klienta` | tréninková tempa (T5, T10, Thalf, Tmar), PB, historie predikcí, cíle, týdenní rozvrh |
| `Poznámky` | kalendář: závody s cílovým časem, dovolené a služebky (omezení tréninku) |
| `Info` | výklad zkratek (ABC cviky, RPE škála) |
| `Platby` | měsíční náklady na trénink a výživu, seznam osobních tréninků |
| `VÝŽIVA` | záznamy z nutričních konzultací |

## Tréninkový plán: struktura listu
| Sloupec | Obsah |
|---|---|
| A `Datum` | rozsah týdne `28/12 - 3/1`, jen na řádku pondělí (v listu 2027 je hlavička prázdná) |
| B `Týden` | pořadové číslo týdne, jen na řádku pondělí |
| C `Den` | `Pondělí` … `Neděle`, pak souhrnný řádek `Celkem km` |
| D `Trénink - plán` | text od trenérky, může být víceřádkový, prázdný = volno |
| E `Trénink - skutečnost` | můj slovní záznam (časy, tempa, tepy úseků) |
| F `Ostatní aktivity` | |
| G `Počet km` | desetinná čárka (`10,5`) |
| H `RPE (1-10)` | |
| I `Komentář/Poznámka/Pocity` | |
| K–M | slovníček zkratek (dvojice zkratka – význam) |

Datum dne = pondělí z rozsahu ve sloupci A + pořadí dne. Rok se odvodí z rozsahu (`28/12 - 3/1` patří
do listu 2027, ale začíná 28. 12. 2026). Řádky `Celkem km` se přeskakují.

## Slovníček (z tabulky)
p pauza/odpočinek · ABC atletická abeceda · cca přibližně · WU warm-up · CD cool down · rov rovinky
(krátké tempové technické úseky) · DS dynamický strečink · prot. protažení · @ tempo · mch mezichůze ·
mkl meziklus · chkl kombinace mezichůze a meziklusu · R rozklusání · V vyklusání

## Příklady zápisů a jak je převést na trénink v hodinkách
| Text v plánu | Kroky |
|---|---|
| `Volný běh 10km` | 1 krok: 10 km, bez cíle |
| `Volný běh 8-10km + 8x100m rov. s mkl` | 9 km (střed rozsahu, nebo „do stisku tlačítka“) · opakuj 8×: 100 m rychle, meziklus (pauza bez délky → do stisku) |
| `Novoroční long run 20,27km` | 1 krok: 20,27 km |
| `Střídavý běh 70min: 10min volně - 10min tempo (@6:00) - …` | střídání 10 min volně / 10 min @6:00 /km (cíl tempa s tolerancí) |
| `R2km, prot., ABC 5min, 2x rov., intervaly: 2x8x400m (@5:30-5:20) s p-1min, po sérii 3min, V2km` | rozklus 2 km · protažení + ABC (do stisku) · 2× rovinka · 2× [8× (400 m @5:20–5:30, pauza 1 min)], mezi sériemi 3 min · výklus 2 km |
| `R2km, prot., ABC 5min, 2x rov., intervaly: 6x1km (@5:45) s p-2min, V2km` | rozklus 2 km · … · 6× (1 km @5:45, pauza 2 min) · výklus 2 km |
| `Osobní trénink (video, ABC)`, `Zátěžový test` | nepřevádí se |

Zápisy jsou pololegální „zkratkopis“: běžné vzory jde parsovat deterministicky, zbytek (a kontrolu)
zvládne LLM, kterému se pošle text dne + slovníček. Výsledek vždy projde náhledem, než jde do hodinek.

## Dotazník klienta
Volný formulář, ne tabulka: hodnoty se hledají podle popisku ve sloupci, ne podle pevné buňky.
- `A:B` osobní údaje a anamnéza (zdravotní údaje: jen lokálně, nikdy do LLM bez výslovného souhlasu)
- `D:F` PB: vzdálenost, čas, tempo
- `H:I` tréninková tempa: `T5`, `T10`, `Thalf` (může být rozsah `5:35-5:40`), `Tmar`
- `J:…` Strava/Garmin predikce: řádek `Datum` s daty měření, pod ním časy pro 5 km až maraton
- `Cíle spolupráce`, `Týdenní rozvrh` (PO … NE → typ tréninku)

Tempa T5/T10/Thalf/Tmar jsou klíčová pro parser: plán často říká jen „tempo“ nebo „v tempu půlmaratonu“
a cílové tempo se doplní odsud. Predikce lze porovnávat s predikcemi, které stahuje runlab z Garminu.

## Poznámky
Řádky `typ/název | datum nebo rozsah (d.m.rrrr, i bez roku) | volný text`. Závody poznáme podle
textu `čas: …` (cílový čas). Dovolené a služební cesty jsou rozsahy dat, v přehledu se zobrazí v kalendáři.

## Platby
`Rok` (jen u prvního měsíce roku) · `Měsíc` (česky) · `Měsíční plán` · `Osobní trénink` · cena · počet ·
`VÝŽIVA` · `Celkem` · `Placeno` (✅). Vpravo seznam osobních tréninků `Datum | Náplň`.

## VÝŽIVA
Řádky `datum | popis konzultace | cena`.

## Možné rozšíření
Sloupec E (skutečnost) teď vyplňuji ručně z hodinek. runlab ho může předvyplnit z aktivity v Garminu
(úseky, tempa, tepy) jako text ke zkopírování, případně zapsat přímo, pokud k tomu bude oprávnění.
