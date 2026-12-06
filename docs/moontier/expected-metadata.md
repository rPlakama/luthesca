# Moontier collection — expected metadata, fallbacks and acceptance thresholds

**Status:** analysis deliverable for task `task-37` (MOONTIER-ANALYZE).
**Collection analysed:** `/home/rplakama/Projects/moontier` — **read-only**; nothing inside it was created, modified, moved, chmod-ed, indexed or copied.
**Code baseline:** `crates/` at Lustheca HEAD `abd75d1` (working tree clean); code was read, never edited.
**Machine-readable companion:** [`docs/moontier/ground-truth.json`](ground-truth.json) (1.15 MB UTF-8 JSON, one entry per media file — see §9 for its schema; it is below the 8 MB threshold so no `.json.gz` is needed).
**Scratch artefacts (not deliverables):** `.nix-state/moontier/analyst/` — `census.py`, `build_gt.py`, `pdfscan.sh`, `pdf-info.raw`, `census-raw.json`, `stats.json`. The whole census is reproducible from those two scripts; rerun cost is ~2 minutes, almost all of it disk I/O.

This document defines **what a full-featured Luthesca library must show for this collection**, what is derivable from the files vs. from folder/filename fallbacks, how the current adapters/scanner behave (with `file:line`), and the acceptance thresholds the tester should assert. It also lists every anomaly that makes the collection a good real-world test bed.

---

## 0. TL;DR

| Quantity | Value |
|---|---|
| Files in collection | 912 (862 media works + 50 non-media) |
| Expected catalogued works | **862** — mangas 660, novels 199, books 2, articles 1 |
| Expected series | **77** — mangas 14, novels 63, books 0, articles 0 |
| Pages available | 64,333 (manga/PDF page counts; 8–297 per work) |
| Chapters available | 60,471 (EPUB spine chapters; 2–3,001 per work) |
| Container metadata present | title 404/862 (46.9 %) · author 466 (54.1 %) · series 355 (41.2 %) · summary 64 (7.4 %) · tags 246 (28.5 %) · language 346 (40.1 %) |
| Expected cover derivable | 861/862 (99.9 %) — embedded 200, first page 661, none 1 |
| Needs folder-derived series | **504/862 (58.5 %) app works; 859/862 have a series after fallback** |
| Needs filename-derived volume/number | **447/862 (51.9 %) app works; 802/862 have an order after fallback** |
| Title fallback needed | 458/862 (53.1 %); 276 of those raw file stems are "noisy" |

**Top gaps in the current code** (details in §8): no folder-derived series (507 works would get no or a wrong series), no filename-derived volume fallback (447), ComicInfo `<Genre>` dropped (187 works lose tags), ComicInfo `<Language>` dropped (145 works lose language), CBR/RAR has no scan-time cover (85 covers missing), fallback titles are raw file stems (276 noisy titles), and `ComicInfo` Count/Year/Publisher/Manga plus series-level metadata have no schema/scan path at all.

A scan of this collection with the current code is expected to report **908 discovered files, 908 changed/needing extraction, 862 catalogued works, 0 non-media archives, 0 errors** (the 46 loose raster files are counted in the internal `raster_images` stat and skipped), and to show only **13 series titles** (vs. 77 expected) — see §8.5.

---

## 1. Method

### 1.1 Read-only guarantees

Every probe opened containers read-only (`Python zipfile` central directories, `unrar lb` / `unrar p -inul` to stdout, `mutool info` / `mutool show`). No page payload was extracted or cached except a ≤16 MiB `ComicInfo.xml` per CBZ/CBR. No `chmod`, no writes, no renames, no indexing copy of media. Sizes/paths were only read.

### 1.2 Tools and passes

| Format | Files | Pass | Tool | What was read |
|---|---:|---|---|---|
| CBZ (`.cbz`, incl. 2 ZIP-magic `.cbr`) | 530 | **full** | Python `zipfile` | Central directory (names/sizes) + root `ComicInfo.xml` data |
| CBR (`.cbr`, RAR magic) | 85 | **full** | `/etc/profiles/per-user/rplakama/bin/unrar` 7.3.1 | `unrar lb` entry list; `unrar p` for `ComicInfo.xml` when present (0 found) |
| EPUB | 201 | **full** | Python `zipfile` + `xml.etree` | `META-INF/container.xml`, OPF package (DC + `<meta>`), manifest/spine, nav/NCX for TOC counts |
| PDF | 46 | **full** | `mutool` 1.27.2 (`nix develop`) | `mutool info <file> 1`: page count, `/Info` title/author, page-1 image presence; `mutool show trailer/Info` |
| Loose JPG/PNG/WebP | 46 | inventory only | `os.stat` | role classification (sidecar/thumbnail), never treated as works |
| Scripts / SQLite | 4 | inventory only | `os.stat`, read-only SQLite for `.archive.sqlite3` schema | non-media classification |

Total media pass: **862 files, no sampling** — the collection is small enough (metadata-only reads) that every media container was opened. Wall time: ~72 s census (disk-I/O bound) + ~27 s for the batched `mutool` PDF pass.

### 1.3 What was not done

* No content hashing of all 29 GB (duplicate detection below uses identical size + identical `[Caps. a-b]` range, not byte comparison).
* No page/image extraction beyond the embedded cover declaration check for EPUB and page counts; no OCR.
* No external/online metadata was fetched. **Every expected value is derived from the file itself, its filename or its folder.** Values that exist only in external databases (e.g. authors of 396 works, summaries of 798 works) are deliberately left `null` and must not be fabricated.
* Language of the content was not detected — only declared `dc:language`/`ComicInfo Language` is reported.

### 1.4 Collection layout observed

```
moontier/                       (29 GB, 912 files)
├── mangas/
│   ├── mangas/                 15 series folders, 660 media files + .archive.sqlite3 + 2 sh.sh
│   └── thumbnails/             3 raster thumbnails (228.jpg, 77.jpg, 83.webp)
├── novels/                     63 series folders, 199 .epub + 40 jpg + 3 png + 1 py
├── books/local/                2 .epub (standalone)
└── articles/HQSE/              1 .pdf (standalone article)
```

The mangas library has one extra directory level (`mangas/mangas/<Series>/<file>`), so the **series folder is the third path component**; in `novels/` it is the **second** path component and 56 works additionally sit in a nested subfolder (`novels/<Series>/EPUB/…`, `…/Novel [EPUB]/…`, `…/Arquivo por Volume/…`, `…/Arquivo Unico/…`).

---

## 2. Census: folder → library mapping and expected work counts

| library folder | Luthesca library `media_type` | formats catalogued | works | expected series |
|---|---|---|---:|---:|
| `mangas/mangas/` | **manga** | cbz ×530, cbr ×85, pdf ×45 | 660 | 14 |
| `novels/` | **novel** | epub ×199 | 199 | 63 |
| `books/local/` | **book** | epub ×2 | 2 | 0 (standalone) |
| `articles/HQSE/` | **book** (`pdf`) | pdf ×1 | 1 | 0 (standalone) |
| **total** | | | **862** | **77** |

Sizes: mangas 27.29 GB, novels 3.20 GB, books 1.85 MB, articles 2.91 MB (sum 30.50 GB decimal = 29 GiB `du`).

Raw extension counts vs. expected catalogued format:

| Raw extension | count | expected `works.format` | note |
|---|---:|---|---|
| `.cbz` | 528 | `cbz` | |
| `.cbr` | 87 | 85 × `cbr` + **2 × `cbz`** | two `.cbr` files are ZIP containers (PK magic); the scanner classifies generic archives by magic (`scanner/fd/classify.rs:212-231`; `formats/archives/probes.rs:35-42`), so they must be catalogued as `cbz` |
| `.pdf` | 46 | 46 × `pdf` | 45 manga volumes + 1 article |
| `.epub` | 201 | 201 × `epub` | all reflowable; 0 fixed-layout (`epub_fxl`) |

### 2.1 Non-media files (must never become works)

| reason | count | examples |
|---|---:|---|
| Downloader database | 1 | `mangas/mangas/.archive.sqlite3` (86 KB, table `archive(entry)` with 2,209 `weebcentral<Series>_<…>` rows — a downloader ledger, not catalog metadata) |
| Helper scripts | 3 | `mangas/mangas/Golden Kamuy (2014)/sh.sh`, `mangas/mangas/Vagabond (1998)/sh.sh` (regenerate `ComicInfo.xml` inside the local collection — **not executable for this task**), `novels/Sentenced to Be a Hero/*.py` (OPF title patch script) |
| Thumbnail cache | 3 | `mangas/thumbnails/228.jpg`, `77.jpg`, `83.webp` |
| Loose art / sidecar images | 43 | 40 × `novels/RE: Zero/ReZero - vNN (Web Novel Edition)-poster.jpg` + 3 png |

Expected scanner behaviour for these: `.sqlite3`, `.sh`, `.py` are **not** in `SCAN_EXTENSIONS` (`formats/types.rs:179-183`) so `fd` never reports them (4 invisible files); the 46 `.jpg/.png/.webp` **are** in `SCAN_EXTENSIONS` and are classified `FileClassification::RasterImage` (`scanner/fd/classify.rs:157-182`, `222-224`) and skipped at extraction (`server/admin/scan.rs:434-440`, "img_dir grouping stage is not part of this task"). Net expected scan report on a fresh DB: **discovered 908 = 862 media + 46 raster, changed 908, updated 862, pruned 0, non_media 0, errors 0**. The 46 raster files are counted in the scanner's internal `raster_images` stat (`scanner/fd/mod.rs:297,350,503`) but are classified `RasterImage`, not `NonMedia`, so `ScanReport.non_media` stays 0 (it only counts `FileClassification::NonMedia`, `scanner/fd/mod.rs:352-354`; `ScanReport` has no raster counter, `server/services.rs:71-100`).

Note for the tester: an `img_dir` implementation must **not** group these sidecar posters/thumbnails into works; for this collection every work is a single file.

---

## 3. Expected works and series totals

* **Works: 862** — mangas **660**, novels **199**, books **2**, articles **1**.
* **Series: 77** — mangas **14**, novels **63**, books **0**, articles **0**.
  * The 15 raw manga series folders collapse to 14 logical series because the two JoJolion folders hold the same Part 8 series (see §7.1).
  * All 63 novel folders are one series each — including 55 "single-work series" where the whole web novel/volume set is one EPUB. Grouping them as a one-work series is the expected folder-derived behaviour.
  * Books/articles are deliberately standalone (`series = null`); the files declare no series and there is no series folder.
* Works with a series after fallback: **859/862 (99.7 %)**. Works with a numeric order after fallback: **802/862 (93.0 %)**; the 60 without one are 57 single-work novels, 2 books and 1 article where volume = not applicable (expected `NULL` is acceptable; `1` is also acceptable for a one-work series).

### 3.1 Expected manga series (14)

| # | expected series | works | source | folder / aliases |
|---:|---|---:|---|---|
| 1 | Blood on the Tracks | 17 | folder | `Blood on the Tracks (2020-2024) (Digital) (LuCaZ)` |
| 2 | Centuria | 108 | folder | — |
| 3 | Golden Kamuy | 31 | metadata | `Golden Kamuy (2014)` + ComicInfo `Series` |
| 4 | Hells Paradise | 13 | folder | aliases `Hell's Paradise`, `Hell's Paradise: Jigokuraku` |
| 5 | JoJo no Kimyou na Bouken Part 7 Steel Ball Run | 24 | folder | alias `JoJo no Kimyou na Bouken Part 7: Steel Ball Run` |
| 6 | JoJo no Kimyou na Bouken Part 8: JoJolion | 54 | folder (merged) | two folders merged; 25 duplicate works inside (see §7.1) |
| 7 | Kenki Renka: Re:Zero kara Hajimeru Isekai Seikatsu † Shinmeitan | 19 | metadata | `Kenki Renka_ Re_Zero kara Hajimeru Isekai Seikatsu † Shinmeitan` |
| 8 | Mob Psycho 100 | 16 | folder | — |
| 9 | The Boxer | 133 | folder | `The Boxer (Digital) (YameteOnii-sama)` |
| 10 | Tokyo Ghoul | 145 | metadata | — |
| 11 | Trigun | 23 | metadata | — |
| 12 | Trigun Maximum | 11 | folder | — |
| 13 | Vagabond | 37 | metadata | `Vagabond (1998)` |
| 14 | Vinland Saga | 29 | folder | `Vinland Saga (2005)` |

"source = metadata" means the folder's works consistently declare a container series (≥60 % majority vote) and that value is the expected display title; "folder" means the cleaned folder name is the expected title.

### 3.2 Expected novel series (63)

Each entry is `series (work_count)`; the folder name equals the series folder in `novels/` unless it needed cleaning. Five series come from metadata majority (`Aportecaria`→**The Apothecary Diaries**, `Konosuba`→**Konosuba: God's Blessing on This Wonderful World!**, `Mushoku Tensei…`→**Mushoku Tensei**, `RE: Zero`→**Re:Zero (Web Novel Edition)**, `RE: Zero Ex`→**Re:Zero Ex**); the rest are folder-derived.

| series (works) | series (works) | series (works) |
|---|---|---|
| Chrysalis (1) | Coiling Dragon (1) | Commanding Wind and Cloud (1) |
| Deep Sea Embers (1) | God of Slaughter (1) | Hail the King (1) |
| Kill the Sun (1) | Konosuba: God's Blessing on This Wonderful World! (15) | Let Me Game in Peace (1) |
| Lightning Is the Only Way (1) | Lord of Mysteries (1) | Lord of Mysteries 2 - Circle of Inevitability (1) |
| Martial God Asura (1) | Martial World (1) | Monarch of Time (1) |
| Monster Paradise (1) | Monster Pet Evolution (1) | Mushoku Tensei (26) |
| My legendary class is Husband of Deathwill Sisters (1) | Nanomancer Reborn – I’ve Become A Snow Girl (1) | Omniscient Reader’s Viewpoint (1) |
| Overgeared (1) | Overlord (16) | Profane Prince of Domination (1) |
| Pursuit of the Truth (1) | Re:Zero (Web Novel Edition) (43) | Re:Zero Ex (8) |
| Realm of Myths and Legends (1) | Reaper of the Drifting Moon (1) | Rebirth of the Thief Who Roamed The World (1) |
| Reformation of the Deadbeat Noble (1) | Regressor Instruction Manual (1) | Reincarnation of the Strongest Sword God (1) |
| Release that Witch (1) | Renegade Immortal (1) | SSS-Class Suicide Hunter (1) |
| Second Life Ranker (1) | Sentenced to Be a Hero (8) | Shadow Slaves (1) |
| Super Detective in the Fictional World (1) | Super God Gene (1) | Supreme Harem God System (1) |
| Supreme Magus (1) | Sword God in a World of Magic (1) | Swordmaster’s Youngest Son (1) |
| Tales of Demons and Gods (1) | Tensei Shitara Slime Datta Ken (1) | The Apothecary Diaries (14) |
| The Beginning After The End (14) | The Second Coming of Gluttony (1) | The Strongest Gene (1) |
| The Tutorial Is Too Hard (1) | The Villain Wants to Live (1) | The Villainess Reverses the Hourglass (1) |
| The World After the End (1) | Throne of Magical Arcana (1) | Trash of the Count’s Family (1) |
| True Martial World (1) | Unlimited Power - The Arcane Path (1) | Warlock of the Magus World (1) |
| World Defying Dan God (1) | Wu Dong Qian Kun (1) | Zhan Long (1) |

The full machine-readable series table (with all aliases/folders and notes) is `ground-truth.json → series`.

---

## 4. Embedded metadata coverage (what the files themselves declare)

### 4.1 CBZ — `ComicInfo.xml` (530 files, **255 present = 48.1 %**)

Three distinct origins produce three field profiles (145 Tokyo Ghoul = full ComicInfo; 19 Kenki Renka + 23 Trigun = Tachiyomi-style with Summary/Genre; 31 Golden Kamuy + 37 Vagabond = `sh.sh`-generated with Volume/Writer/Year but no Title/Genre/Language). 275 CBZ have no ComicInfo at all: The Boxer 133, Centuria 108, Blood on the Tracks 17, Hells Paradise 13, the 2 ZIP-magic JoJolion `.cbr` files, and the 2 real `.cbz` files in the first JoJolion folder (273 `.cbz` + 2 ZIP-magic `.cbr`).

| ComicInfo field | files | % of CBZ | % of CI | expected use | currently persisted |
|---|---:|---:|---:|---|---|
| `Title` | 187 | 35.3 % | 73.3 % | work title | yes |
| `Series` | 255 | 48.1 % | 100 % | series grouping | yes |
| `Number` | 255 | 48.1 % | 100 % | `works.series_order` | yes |
| `Volume` | 68 | 12.8 % | 26.7 % | `works.series_order` | yes |
| `Writer` | 255 | 48.1 % | 100 % | `works.author` | yes |
| `Penciller` | 0 | 0 % | 0 % | author fallback | (fallback path exists, unused here) |
| `Summary` | 42 | 7.9 % | 16.5 % | `works.summary` | yes |
| `Genre` | 187 | 35.3 % | 73.3 % | tags (`Horror, Supernatural, Drama, Seinen`, …) | **no** |
| `Language` | 145 | 27.4 % | 56.9 % | `works.language` (`es`) | **no** |
| `Count` | 213 | 40.2 % | 83.5 % | series/volume count | **no schema field** |
| `Year` | 110 | 20.8 % | 43.1 % | publication year | **no schema field** |
| `Publisher` | 145 | 27.4 % | 56.9 % | publisher | **no schema field** |
| `Manga` | 213 | 40.2 % | 83.5 % | reading direction (`Yes`, `YesAndRightToLeft` ×145) | **no schema field** |
| `Inker`, `CoverArtist` | 145 each | 27.4 % | 56.9 % | credits | **no schema field** |
| `Translator`, `Web` | 42 each | 7.9 % | 16.5 % | credits/link | **no schema field** |

### 4.2 CBR — no metadata at all

85 RAR containers (JoJo Part 7 24, JoJolion folder 1 25, JoJolion folder 2 25, Trigun Maximum 11): **0 contain `ComicInfo.xml`**, 0 have embedded metadata. Expected metadata for all 85 comes from folder (series) + filename (volume + title). Note the current adapter also never reads a CBR `ComicInfo.xml` (`formats/archives/probes.rs:70-88` vs. `:59-63` for ZIP) — a latent gap that this collection does not exercise.

### 4.3 EPUB — OPF (201 files: 199 novels + 2 books)

| OPF field | files | % | expected use | currently persisted |
|---|---:|---:|---|---|
| `dc:title` | 201 | 100 % | work title | yes |
| `dc:creator` | 195 | 97.0 % | author(s), joined with `, ` | yes |
| `dc:language` | 201 | 100 % | `works.language` | yes |
| `dc:description` | 22 | 10.9 % | summary (plain text, adapter caps at 2,000 chars; max observed 1,376) | yes |
| `dc:subject` | 59 | 29.4 % | tags | yes |
| `calibre:series` (61) / `belongs-to-collection` (41) | 100 | 49.8 % | series grouping | yes |
| `calibre:series_index` / `group-position` | 100 | 49.8 % | `works.series_order` | yes |
| declared cover resolvable (cover-image/meta/guide) | 200 | 99.5 % | `works.cover_id` | yes |
| EPUB3 nav document / NCX | 118 / 191 | 58.7 % / 95.0 % | chapter titles/TOC | yes |
| spine HTML items > 0 | 201 | 100 % | `works.chapter_count` | yes |
| fixed-layout (`pre-paginated`) | 0 | 0 % | would be `epub_fxl` pages pipeline | n/a |

EPUB languages declared: `pt-br` 74, `en` 74, `pt` 30, `en-us` 23.

### 4.4 PDF — `/Info` dictionary (46 files)

| field | files | expected use | currently persisted |
|---|---:|---|---|
| `/Info /Title` | 16 (34.8 %) | work title; all 16 are Mob Psycho 100 volumes | yes |
| `/Info /Author` | 16 (34.8 %) | author (`ONE`) | yes |
| page count (`/Pages`) | 46 (100 %) | `works.page_count` | yes |
| outline/TOC | not probed by this census (the MuPDF adapter reads `outlines()` at `formats/mupdf/mod.rs:337-340`; manga scans are not expected to carry outlines) | TOC | yes (likely empty) |

The 29 Vinland Saga PDFs and the HQSE article declare **no** Title/Author, so their titles must fall back to the filename; author is `null` (not derivable from the file — do not invent "Makoto Yukimura"; external metadata is out of scope for this deliverable).

### 4.5 Consolidated coverage (expected, after fallbacks)

| library/format | works | title (meta) | author | series (meta) | series incl. folder | summary | tags | language | cover derivable | page / chapter count | order (meta) | order incl. filename |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| mangas/cbz | 530 | 187 (35.3 %) | 255 (48.1 %) | 255 (48.1 %) | 530 (100 %) | 42 (7.9 %) | 187 (35.3 %) | 145 (27.4 %) | 530 (100 %) | 530 / 0 | 255 (48.1 %) | 530 (100 %) |
| mangas/cbr | 85 | 0 | 0 | 0 | 85 (100 %) | 0 | 0 | 0 | 85 (100 %) | 85 / 0 | 0 | 85 (100 %) |
| mangas/pdf | 45 | 16 (35.6 %) | 16 (35.6 %) | 0 | 45 (100 %) | 0 | 0 | 0 | 45 (100 %) | 45 / 0 | 0 | 45 (100 %) |
| novels/epub | 199 | 199 (100 %) | 193 (97.0 %) | 100 (50.3 %) | 199 (100 %) | 20 (10.1 %) | 57 (28.6 %) | 199 (100 %) | 198 (99.5 %) | 0 / 199 | 100 (50.3 %) | 142 (71.4 %) |
| books/epub | 2 | 2 (100 %) | 2 (100 %) | 0 | 0 (n/a) | 2 (100 %) | 2 (100 %) | 2 (100 %) | 2 (100 %) | 0 / 2 | 0 | 0 |
| articles/pdf | 1 | 0 | 0 | 0 | 0 (n/a) | 0 | 0 | 0 | 1 (100 %) | 1 / 0 | 0 | 0 |
| **all** | **862** | **404 (46.9 %)** | **466 (54.1 %)** | **355 (41.2 %)** | **859 (99.7 %)** | **64 (7.4 %)** | **246 (28.5 %)** | **346 (40.1 %)** | **861 (99.9 %)** | **661 / 201** | **355 (41.2 %)** | **802 (93.0 %)** |

"order incl. filename" for novels is 142/199 because 57 stand-alone web novels have no volume notion at all. Cover "derivable" means embedded cover (200 EPUB) or first raster page (530 CBZ + 85 CBR + 46 PDF = all 661 page-pipeline works); "current adapter extracts" is only 776/862 (§8.3).

---

## 5. Fallback expectations

### 5.1 Folder-derived series

**Rule.** For every work under `mangas/mangas/<Series>/…` or `novels/<Series>/…`, derive `series` from the **series folder** (third path component for mangas, second for novels; nested subfolders are skipped). If ≥60 % of the works in that folder declare the same container series (ComicInfo `Series` / OPF `calibre:series`/`belongs-to-collection`, compared case/punctuation-insensitively), the expected series title is that declared value (majority spelling); otherwise it is the cleaned folder name.

**Folder-name cleaning algorithm** (implemented in the scratch census, reproducible): strip a trailing release tail of the form ` - [Completo] _ Traduzido por X`; remove all `[...]` and `(...)` groups; convert the `_` conventions (`X_ Y` → `X: Y`, remaining `_` → `:`); collapse whitespace; trim `- – — : . , _`. Examples:

| raw folder | expected series |
|---|---|
| `Blood on the Tracks (2020-2024) (Digital) (LuCaZ)` | Blood on the Tracks |
| `The Boxer (Digital) (YameteOnii-sama)` | The Boxer |
| `JoJo no Kimyou na Bouken Part 8_ JoJolion` | JoJo no Kimyou na Bouken Part 8: JoJolion |
| `Kenki Renka_ Re_Zero kara Hajimeru Isekai Seikatsu † Shinmeitan` | Kenki Renka: Re:Zero kara Hajimeru Isekai Seikatsu † Shinmeitan |
| `Mushoku Tensei_ Jobless Reincarnation (LN) - [Completo] _ Traduzido por Tsundoku Traduções` | metadata majority → Mushoku Tensei |
| `Aportecaria` (folder typo) | metadata majority → The Apothecary Diaries |
| `Golden Kamuy (2014)`, `Vagabond (1998)`, `Vinland Saga (2005)` | Golden Kamuy, Vagabond, Vinland Saga |

**Coverage:** folder gives the only series signal on 504 works (275 CBZ, 85 CBR, 45 PDF, 99 novels). After fallback **859/862** works have a series. The expected title may differ from the folder spelling (10 series use the metadata majority spelling); each series' `aliases` in `ground-truth.json → series` lists every acceptable spelling (folder variants, metadata variants, title-cased variants such as `RE: Zero`/`Re:Zero`).

**Duplicate folders:** the two JoJolion folders must map to **one** expected series (§7.1); `series.source = "folder_merged"` marks it.

### 5.2 Filename-derived volume / number

Patterns found and expected parsing (first match wins; files that also declare metadata use metadata, filename is fallback):

| pattern | regex (case-insensitive) | example | works matched | kind |
|---|---|---|---:|---|
| `Vol.` / `Volume` / `Vol` + N | `(?<![a-z])vol(?:ume)?\.?\s*(\d+(?:\.\d+)?)` | `Vinland Saga Vol.01.pdf`, `Trigun Maximum - Volume 01 .cbr`, `Vol. 21 [Caps. 180-188].cbz` | 313 | volume |
| `vNN` | `(?<![a-z])v\s*(\d{1,3})` | `Blood on the Tracks v01 (2020)…`, `ReZero - v01 (Web Novel Edition)` | 60 | volume |
| `Chapter` / `Capítulo` / `Ch.` / `Cap.` + N | `(?<![a-z])(?:chapter\|cap[ií]tulo\|ch\|cap)\.?\s*(\d+(?:\.\d+)?)` | `Chapter 001.cbz`, `Capítulo 76`, `unofficial_Ch. 13.5`, `Ch. 20.5` | 295 | chapter |
| `[Caps. A-B]` range | `(?<![a-z])caps?\.\s*(\d+)\s*[-–]\s*(\d+)` | `Vol. 01 [Caps. 001-010]`, `Vol. 100 [Caps. 077 - 080]` | 115 | (evidence only; does not become `series_order`) |
| bare trailing number | `^(.+?)[\s_-]+(\d{1,4})(?:[_](\d{1,2}))?$` after removing `(...)`/`[...]` | `The Boxer 001 (2020) (Digital)…`, `The Boxer 122_1…` | 133 | chapter |
| fractional suffix | `8_5`, `051_1`, `122_1` | `The Beginning After The End - Volume 8_5.epub`, `The Boxer 093_4…` | 18 | decimal 8.5 / 51.1 / 122.1 |
| (no pattern) | — | single-work novels, books, article; +1 work (`Re:IF`) whose order comes only from OPF `group-position` | 61 | — |

Notes:
* `The Boxer` files have **no volume/chapter keyword** — the bare trailing number is a chapter; expected `series_order_kind = "chapter"`.
* JoJo volume numbers are series-global (`Part 7` = Vol. 81–104, JoJolion folder 2 = Vol. 105–129; folder 1 = Vol. 01–27). Expected `series_order` is the filename number as-is; 49 works carry the `global_volume_numbering` flag so the tester knows not to expect part-local 1..N.
* `[Caps. A-B]` ranges are recorded (115 works) but are **not** the expected `series_order`: the volume prefix is authoritative; ranges are useful only as chapter-range metadata (the current schema has no chapter-range column).
* Expected order coverage: **802/862 (93.0 %)** — 355 from metadata, **447 from filename**. Only 60 works have no order: 57 single-work novels, 2 books, 1 article (`series_order = null` expected).
* The archive adapter's `series_order` uses ComicInfo `Number` before `Volume` (`formats/archives/mod.rs:308-312`); for this collection `Number == Volume` whenever both exist, and Tokyo Ghoul/Kenki/Trigun only have `Number` (chapter numbers).

### 5.3 Filename-derived title

458 works have no embedded title (343 CBZ, 85 CBR, 29 PDF, 1 article). Expected title = deterministic cleaned stem:

1. drop `[...]` groups (release/scanlation tags such as `[ShadowCam]`, `[Caps. 001-010]`),
2. drop `(...)` groups (years, `(Digital)`, `(LuCaZ)`, `(Web Novel Edition)`),
3. `_` → space,
4. collapse whitespace, trim `- – — . , _`.

Examples: `Blood on the Tracks v01 (2020) (Digital) (LuCaZ).cbz` → `Blood on the Tracks v01`; `Tokyo Ghoul - Capítulo 10 [ShadowCam].cbz` → title from ComicInfo (`Capítulo 10`) — this one has metadata; `Vol. 81 [Caps. 001 - 005].cbr` → `Vol. 81`; `The Boxer 001 (2020) (Digital) (YameteOnii-sama).cbz` → `The Boxer 001`; `Golden Kamuy - Satoru Noda - Vol. 1.cbz` → `Golden Kamuy - Satoru Noda - Vol. 1`; `HighQualitySoftwareEnginnering.pdf` → `HighQualitySoftwareEnginnering`.

Of the 458 fallback works, 182 raw stems already equal the cleaned title; the other **276 raw stems contain release tags/parentheses/underscores** and are "noisy" if used verbatim. `ground-truth.json` keeps `expected.title` = cleaned title and, for fallback works, a `title_alternatives` array `[raw stem, cleaned stem]` so the tester can accept either implementation — exact metadata titles are meanwhile required for the 404 works that declare one.

Current code uses the **raw stem** (`archives/mod.rs:297-302` + `497-502`, `epub/mod.rs:63-66`, `mupdf/mod.rs:317`, `scan.rs:478-485`), so 276 titles will be more noisy than expected; non-empty/no-`Untitled` is already satisfied.

### 5.4 Cover fallback

| source | works | expected | current adapter |
|---|---:|---|---|
| EPUB embedded cover (cover-image/`meta name=cover`/guide/`*cover*` image) | 200 | ✓ | ✓ (200) |
| First raster page of CBZ/PDF (zip/tar backend, PDF page 0) | 530 + 46 = 576 | ✓ | ✓ (same 576) |
| **CBR (RAR) first page** | 85 | ✓ (derivable by unpacking the first page like a page read) | ✗ (no cover at scan; `archives/mod.rs:315-325`) |
| EPUB with images but no declared cover (`novels/RE: Zero Ex/Tsugihagu.epub`, 4 images) | 1 | `cover_present = false` acceptable; a first-image fallback is a nice-to-have | ✗ |

Expected cover coverage **861/862 (99.9 %)** = 200 embedded + 576 CBZ/PDF first page + 85 CBR first page, with Tsugihagu (images, no declared cover) left out; current **776/862 (90.0 %)**; acceptance target ≥95 %.

### 5.5 Fields with no fallback (must stay `null` rather than be invented)

* **author** — absent for 396 works (all CBR/PDF except Mob Psycho, half the CBZ, 6 EPUB). No filename/folder encodes an author except `Golden Kamuy - Satoru Noda - Vol. 1` (author also in ComicInfo). Do not fabricate.
* **summary** — absent for 798 works (ComicInfo Summary 42 + EPUB description 22).
* **language** — absent for 516 works (only 145 ComicInfo + 201 EPUB declare one). Declared `es` on Tokyo Ghoul even though filenames are Portuguese-looking; use the declared value.
* **tags** — absent for 616 works (ComicInfo Genre 187, EPUB subjects 59).
* **series** for the 2 books + 1 article — expected `NULL` (standalone).
* **year/publisher/volume count/reading direction** — present in ComicInfo but the schema has no columns (§8.2). They should not be asserted from the DB.

---

## 6. Acceptance thresholds

Measure against `ground-truth.json → works` (match by `path` relative to `/home/rplakama/Projects/moontier`; the catalog stores absolute `fs_path`). All string comparisons should be whitespace-normalized; case-insensitive + alias-aware for series; never assert fabricated values for works whose expected value is `null`.

| # | Field | Threshold | Expected denominator | Notes |
|---|---|---|---:|---|
| A1 | Catalogued works | **exactly 862** (mangas 660, novels 199, books 2, articles 1) | 862 | no media file skipped, no non-media catalogued |
| A2 | Format ids | exact: `cbz` 530, `cbr` 85, `pdf` 46, `epub` 201 | 862 | the 2 ZIP-magic `.cbr` **must** be `cbz` |
| A3 | Scan report | discovered 908, changed 908, updated 862, pruned 0, non_media 0, errors 0, aborted_roots 0 | — | fresh DB; 4 non-extension/hidden files never discovered; 46 loose rasters skipped but not in `non_media` |
| A4 | `works.title` non-empty, never `"Untitled"` | 100 % | 862 | current code already satisfies |
| A5 | title exact vs expected | 100 % of the 404 metadata titles; 95 % of the 458 fallback titles | 862 | fallback: equal to cleaned title *or* raw stem (`title_alternatives`) |
| A6 | `works.author` | 99 % of 466 declared extracted exactly (`comicinfo writer` = `penciller` fallback, EPUB creators joined `, `, PDF `/Author`) | 466 | `NULL` required where expected is `null` (396 works); no placeholders |
| A7 | series grouping | 100 % of 859 works have `series_id` (mangas+novels); books/articles may be `NULL` | 859 | current code: 355 |
| A8 | series title | 95 % equal to `expected.series` or a documented alias (normalized) | 859 | expected 77 distinct series; acceptable DB count 75–82 (metadata-variant/JoJolion-merge implementations can legitimately land 78–81) |
| A9 | `works.series_order` | 95 % of 802 exact (f32-comparable, tolerance 1e-3); `NULL` where expected `NULL` | 802 | current code: 355 |
| A10 | `works.cover_id` | ≥95 % for expected-cover works | 861 | current 776 = 90 %; CBR 85 are the gap |
| A11 | `works.language` | 99 % of 346 declared exact (case-insensitive) | 346 | current 201 (ComicInfo Language dropped) |
| A12 | `works.summary` non-empty vs declared | 95 % of 64 | 64 | current matches |
| A13 | tags | ≥90 % of 246 works with declared genre/subjects have ≥1 work_tag; tags must be the declared strings split on `,` (ComicInfo) or subject list (EPUB) | 246 | current 59; writer drops tags >128 chars (1 work) |
| A14 | `works.page_count` | 100 % exact for the 661 page-pipeline works (manga 660 + article 1), 0 for text works | 661 | ranges 8–297 |
| A15 | `works.chapter_count` | 100 % > 0 and equal to spine HTML count for the 201 EPUBs (front-matter differences tolerated within the `[toc_entries, spine_html]` band; ±2 around the expected value is a pragmatic tolerance) | 201 | ranges 2–3,001 |
| A16 | skip list | 0 works whose path is in `non_media[]`; none of the 3 thumbnails/43 sidecars/scripts/sqlite catalogued | 50 | raster-only files are skipped |
| A17 | duplicates | Catalog should index both JoJolion files (no dedupe implemented); 25 duplicate work pairs are a collection property, not a failure | — | see §7.1 |
| A18 | `fs_path` | canonical absolute path under the scan roots; path bytes preserve Unicode/spaces/trailing spaces | 862 | 204 paths are non-ASCII, 11 have trailing whitespace in the file name |

Suggested SQL sanity checks (`library.db`): `SELECT count(*) FROM works` = 862; `SELECT format, count(*) FROM works GROUP BY format`; `SELECT count(*) FROM works WHERE series_id IS NULL` = 3; `SELECT count(*) FROM series` = 77; `SELECT count(*) FROM works WHERE cover_id IS NULL` = 1 expected (≈86 today: 85 CBR + Tsugihagu).

---

## 7. Anomalies, traps and limitations

### 7.1 Duplicate JoJolion folders + overlapping scans (biggest trap)

* Two folders claim the same series: `JoJo no Kimyou na Bouken Part 8_ JoJolion` (27 files = 25 CBR for Vol. 01–25 + 2 CBZ for Vol. 26/27) and `JoJo's Bizarre Adventure Part 8- JoJolion` (27 files = 25 RAR CBR for Vol. 105–129 + 2 ZIP-magic `.cbr` files both labelled `Vol. 26`, covering Caps. 103–110).
* **25 pairs are identical in byte size and identical in `[Caps. A-B]` range** (e.g. `JoJolion - Vol. 01 [Caps. 001 - 005].cbr` ↔ `Vol. 105 [Caps. 001 - 005].cbr`) — almost certainly the same scans with different numbering. The 2 remaining files in the second folder are `Vol. 26 [Caps. 103 - 106]` and `Vol. 26 [Caps. 107 - 110]`.
* Expected behaviour: both files of a pair are catalogued (the app has no dedupe), and both folders map to **one** expected series (§3.1 #6). `duplicate_content` + `duplicate_of` in the GT mark the 50 files of the 25 duplicate pairs. The 2 ZIP-magic files in the second folder share the expected **`series_order = 26`** (both are named Vol. 26 even though one covers Caps. 103–106 and the other 107–110) — tolerated, both flagged; the first folder's Vol. 26/27 are `.cbz` re-packs of the same chapters and are therefore *not* size-identical (probably still duplicate content).
* Numbering is series-global for JoJo: Part 7 is Vol. 81–104, JoJolion folder 2 is Vol. 105–129. Use the filename number as expected order; do not "fix" it to 1..N.

### 7.2 Other series/naming anomalies

| anomaly | evidence | expected handling |
|---|---|---|
| Folder typo `Aportecaria` while titles say "The Apothecary Diaries" | 14 novels | expected series from metadata majority (`The Apothecary Diaries`); alias `Aportecaria` |
| Folder `Hells Paradise`, filenames `Hell's Paradise Vol.NN` | 13 CBZ | expected `Hells Paradise`; alias `Hell's Paradise` |
| Konosuba title variants: `…World!` ×13, `…World` ×1, `Konosuba` ×1 | 15 novels | canonical `Konosuba: God's Blessing on This Wonderful World!`; 1 `series_metadata_conflict` |
| `RE: Zero Ex` folder contains 6 `ReZero Ex - Volume N` + `Re_Zero - Rota do Orgulho (…).epub` (metadata series `Re:IF − Começando a Vida em Outro Mundo`) + `Tsugihagu.epub` (fan-story) | 8 novels | expected folder series `Re:Zero Ex`; one flagged `series_metadata_conflict`, one `missing_creator_metadata` + `no_declared_cover`; both are single/dual-chapter works |
| Overlord (16), Sentenced to Be a Hero (8), The Beginning After The End (14) declare **no** calibre series → folder fallback mandatory | 38 novels | expected `Overlord`, `Sentenced to Be a Hero`, `The Beginning After The End` |
| Mushoku Tensei: 21/26 declare `calibre:series=Mushoku Tensei`, 5 don't | 26 novels | expected `Mushoku Tensei`; 5 `series_from_folder` works will land in a differently-named series unless folder canonicalisation is applied (alias accepted) |
| TBATE folder holds an **omnibus** (`Arquivo Unico/…epub`) *and* 13 per-volume EPUBs | 14 works | all catalogued; omnibus flagged `omnibus_in_series_with_volume_files`; expected order `null` for the omnibus, 1–12/8.5 for volumes |
| 55 novel folders contain exactly one EPUB (whole web novel in one file) | 55 works | expected: series with 1 work; `series_order = null` |
| 6 Sentenced/Re:Zero-Ex EPUBs declare no `dc:creator`; 1 EPUB has no cover | 6/1 files | author `null`, cover expectation false for Tsugihagu |
| 2 `.cbr` files are ZIP containers (`Vol. 26 …cbr` in JoJolion folder 2) | 2 files | expected `format = cbz` (`archive_magic_mismatch` flag); title/series/order still from folder+filename; both have no ComicInfo |

### 7.3 Filename / encoding anomalies

* **11 files with a trailing space** before the extension: `Trigun Maximum - Volume 01 .cbr` … `Volume 11 .cbr` — must be preserved and parsed (`Volume N`).
* **2 unbalanced brackets**: `Sentenced to Be a Hero - Volume 07 [Yen Press][Kob_translated.epub`, `…08 […`. `fd`/`std::path` handle them, but tag-stripping heuristics must not panic.
* **51 filenames where `_` encodes punctuation**: `Omniscient Reader_s Viewpoint_.epub`, `Swordmaster_s Youngest Son.epub`, `Trash of the Count_s Family.epub`, `Nanomancer Reborn _ I_ve Become A Snow Girl_.epub`, `My legendary class is Husband of Deathwill Sisters__.epub`, `Mushoku Tensei_ Jobless Reincarnation Vol. N - …`. These have OPF titles (only the last one's titles are clean) — but folder series names need the `_`→`:` rule (§5.1). Note the EPUB **titles** for Overlord/TBATE are filename-like (`Overlord - Volume 01 - O Rei Undead`), which is the correct expected title (files declare it).
* **204 paths / 155 filenames contain non-ASCII characters**: `†` (Kenki Renka), `–`/`—`, curly `’`, `−`, Portuguese accents, `°`, `:` in folder names (`RE: Zero`, valid on Linux). The scanner explicitly preserves non-UTF-8/lossy names (`fs_path` is a lossy-display path); all 862 here are valid UTF-8, but spaces, quotes, colons and trailing spaces must survive.
* **18 fractional numbers**: `Tokyo Ghoul` `Capítulo 1.5` and `48.5` (2), `Kenki Renka` `Ch. 1.1`/`13.5` (2), `Trigun` `Ch. 13.5`/`20.5` (2), `The Boxer` `051_1…051_5`/`093_1…093_5`/`122_1` (11), `The Beginning After The End - Volume 8_5` (1). Decimal/fractional `series_order` must be supported (`REAL` column, so fine).
* **115 works carry `[Caps. A-B]` ranges** (JoJo 78, Vagabond 37). Useful for future chapter-range metadata; not needed for `series_order`.
* 428 works are **chapter-numbered** rather than volume-numbered (`Centuria` 108, `Tokyo Ghoul` 145, `The Boxer` 133, `Trigun` 23, `Kenki Renka` 19); 374 are volume-numbered.
* Most works are in **Portuguese/Spanish/English** web translation sets; `ComicInfo Language` declares `es` for Tokyo Ghoul. There is no reliable way to infer language for the other 516 works — leave `null`.
* One EPUB subject (`books/local/Guerra_dos_Chips.epub`) contains U+00AD soft hyphens and is 291 chars — **1 `tag_exceeds_writer_cap`** (writer drops tags >128 chars, `server/admin/write.rs:241-245`) and `tag_contains_soft_hyphens`; expected tags keep the raw string, the DB may legitimately drop it.

### 7.4 Non-media traps

`mangas/mangas/.archive.sqlite3` is a *hidden* file, so `fd --no-hidden` never even sees it; the two `sh.sh` scripts would rewrite `ComicInfo.xml` inside the collection if executed — **never run them** during testing. `mangas/thumbnails/` and the RE:Zero `-poster.jpg` files are raster images discovered by `fd` but correctly skipped as `RasterImage` (no `img_dir` grouping exists). Do not assert `mangas/thumbnails` or `novels/**/*.jpg` appear anywhere in the catalog.

### 7.5 Limitations of this analysis

* Duplicate detection is by size+range, not hashing — none of the 25 pairs was byte-compared; the Vol. 26/27 `.cbz` re-packs in the first JoJolion folder are probably duplicates of the second folder's ZIP-in-`.cbr` files but differ in packaging, so they are not flagged.
* `chapter_count` is the **spine HTML item count** (what the current adapter persists), not a curated chapter count; front matter (cover/title/copyright pages) may make it slightly larger than the TOC. `toc_entries` (nav/NCX) is recorded in the census for reference but can be larger than the spine count for multi-level TOCs (55 EPUBs) — acceptance A15 tolerates that.
* EPUB descriptions are stored capped at 2,000 chars (adapter cap, `epub/opf.rs:314-319`); no description here exceeds it.
* No external metadata: 396 works without author, 798 without summary, 516 without language, 616 without tags are **data limitations of the collection**, not bugs.
* CBR metadata: the adapter's RAR probe lists entries only; page counts are exact, but no ComicInfo is read (moot here: 0/85 have one).
* PDF: only `/Info` + page count + page-0 renderability were probed; 29 Vinland PDFs have no `/Info` at all.
* The timestamps in `created_at`/`updated_at` are scan-time, never metadata; do not compare them.

---

## 8. Field-by-field gap analysis vs. current code

All file references are `crates/luthesca-server/src/…` unless stated. Code was read at HEAD `abd75d1`; nothing was edited.

### 8.1 What the adapters already extract

**Format matrix / registry / traits** — `formats/types.rs:82-176` declares the `works.format` ids and pipelines (`cbz/cbr/pdf/…` = `Pages`, `epub/…` = `Text`); `types.rs:365-403` is `InspectedWork` (title, sort_title, author, series_title, series_order, summary, language, page_count, chapter_count, chapters, toc, cover, tags). `formats/registry.rs` maps format-id → adapter; `formats/traits.rs:93-138` is the `FormatAdapter` contract (`inspect`, `read_page`, `read_chapter`); `formats/payload.rs` only carries render `AcceptCaps`/payloads — **no metadata** there. `scanner/fd/classify.rs:212-231` classifies files; generic archives are sniffed by magic (`:242-…`), raster-only archives classify as `NonMedia` (`MIN_COMIC_PAGES = 1`, `:27`).

**Archive adapter (CBZ/CBR/CB7/CBT)** — `formats/archives/mod.rs:295-327` (`inspect_archive`):

* title: ComicInfo `<Title>` else **raw file stem** (`:297-302`, `file_stem_lossy` at `:497-502`);
* `page_count` = number of raster entries (`:304`, `ArchiveProbe::page_count`);
* from ComicInfo only: `author` ← `Writer|Penciller`, `series_title` ← `Series`, `series_order` ← `Number` else `Volume` (`:306-313`);
* summary ← ComicInfo `<Summary>`;
* cover: extracted from the first page **only for zip/tar backends** (`:315-325`);
* `language` and `tags` are never set for archives.

The ComicInfo parser (`formats/archives/comic_info.rs:5-18` struct, `:90-104` assignment) reads exactly `Title`, `Series`, `Number`, `Volume`, `Writer|Penciller`, `Summary`; every other element falls into `_ => {}` (`:103`). ZIP and TAR probes read the file (`probes.rs:59-63`, `:124-126`); the RAR probe (`:70-88`) and 7z probe (`:90-…`) never look at `ComicInfo.xml`.

**EPUB adapter** — `formats/epub/mod.rs:61-78` → `book.rs:80-110`: title, authors joined `, `, language (lower-cased), description (HTML-stripped, capped 2,000), series + series_index, subjects→tags, cover, chapters from spine/TOC; OPF parsing in `epub/opf.rs` (`apply_meta` `:200-238` handles `cover`, `calibre:series`, `calibre:series_index`, `belongs-to-collection`, `group-position`, `rendition:layout`; `cover_href` precedence `:109-146`). Fixed-layout branch `epub/pages.rs:34-78` sets the same fields except tags (pages pipeline). Conversion to `InspectedWork` in `markup/mod.rs:222-240`.

**PDF adapter (MuPDF)** — `formats/mupdf/mod.rs:316-363`: title (`/Title` else stem), author (`/Author`), page_count, outline TOC, cover = rendered page 0. No summary/language/tags/series.

### 8.2 What the scan writer persists / loses

`server/admin/scan.rs:472-546` builds `WorkWrite` from `InspectedWork`; `server/admin/write.rs:165-272` upserts it; `migrations_library/0001_init.sql:59-128` is the schema.

| `InspectedWork` field | destination | persisted? | reference |
|---|---|---|---|
| `title` | `works.title` (fallback stem/`Untitled` at `scan.rs:478-485`) | yes | `write.rs:169-204` |
| `sort_title` | `works.sort_title` (computed via `services::sort_title`) | yes | `scan.rs:486-489`, `services.rs:407-415` |
| `author` | `works.author` | yes | `write.rs:172`, `:193` |
| `summary` | `works.summary` | yes | `write.rs:172`, `:194` |
| `language` | `works.language` | yes (when adapter provides) | `write.rs:172`, `:195` |
| `series_title` | `series` row via `ensure_series` | yes, **only if non-empty** (`scan.rs:491-504`) | `write.rs:280-311` |
| `series_order` | `works.series_order` (`REAL`) | yes | `write.rs:169-171`, `:188` |
| `page_count` | `works.page_count` | yes | `write.rs:177`, `:199` |
| `chapter_count` | `works.chapter_count` + `chapters` rows (`title` fallback `"Chapter {idx}"`) | yes | `write.rs:209-234` |
| `cover` | `works.cover_id` via cover pipeline | yes (when `Some`) | `scan.rs:505-522`, `write.rs:314-…` |
| `tags` | `tags`/`work_tags`, kind `'genre'`, **tags >128 chars dropped** | yes (when adapter provides) | `write.rs:236-268` |
| `chapters`/`toc` | `chapters` table; TOC itself not persisted (chapter titles only) | partly | `write.rs:214-234` |

**Lost / absent:**

1. `ComicInfo Count`, `Year`, `Publisher`, `Manga` (reading direction), `Translator`, `Web`, `Inker`, `CoverArtist`, `PageCount`, `Pages` — parsed nowhere and/or **no schema column** (`comic_info.rs:90-104`; `0001_init.sql:71-103` has no year/publisher/count/reading-direction columns). `Penciller` is only read as the author fallback (`comic_info.rs:99-101`), never persisted as a separate credit.
2. Series-level `author`/`summary`/`cover_id` columns exist (`0001_init.sql:64-66`) but `ensure_series` always writes `NULL` (`write.rs:297-309`) — series rows are title-only; no series cover is ever set.
3. No folder- or filename-derived series/order/title: `series_title`/`series_order` are only ever assigned from container metadata (`archives/mod.rs:307-312`, `epub/book.rs:85-86`→`markup/mod.rs:230-231`, `epub/pages.rs:51-52`); `scan.rs:491-504` creates a series row only when the container declared one. A repo-wide search shows no `parent()`/folder/filename fallback in `formats/` or `scanner/`.
4. ComicInfo `Genre`/`Language` never reach `InspectedWork.tags`/`.language` (`archives/mod.rs:305-314`), so they never reach the DB.
5. CBR (RAR) covers: `archives/mod.rs:315-325` skips non-zip/tar backends at scan time, and `scan.rs:505-522` has no first-served-page fallback; the comment says the cover pipeline *can* use the first served page, but nothing implements it at scan time.
6. The `tags`/`toc` of fixed-layout EPUBs are dropped (`pages.rs` never sets `work.tags`), irrelevant here (0 fixed-layout files).
7. `chapter_count`/`chapters` are 0/empty for page-pipeline works by design (correct), but `[Caps. A-B]` ranges from filenames are ignored, so no chapter rows for manga volumes (acceptable for the pages pipeline; a future feature).

### 8.3 Current vs. expected: measured gap table

Simulation of the exact current extraction (`current` = what the adapters above put in `InspectedWork`):

| field | expected available | current adapter extracts | exact | wrong value | missing | root cause |
|---|---:|---:|---:|---:|---:|---|
| title | 862 | 862 | 586 | 276 | 0 | fallback title = raw stem, not cleaned (`archives/mod.rs:297-302`, `epub/mod.rs:63-66`, `scan.rs:478-485`) |
| author | 466 | 466 | 466 | 0 | 0 | — (396 works declare no author) |
| series | 859 | 355 | 352 | 3 | **504** | container-only `series_title` (`archives/mod.rs:307`, `markup/mod.rs:230`); no folder fallback (`scan.rs:491-504`) |
| series_order | 802 | 355 | 355 | 0 | **447** | container-only (`archives/mod.rs:308-312`, `epub/opf.rs:218-232`); no filename fallback |
| summary | 64 | 64 | 64 | 0 | 0 | — |
| tags | 246 | 59 | 59 | 0 | **187** | ComicInfo `<Genre>` dropped (`comic_info.rs:90-104`); archive adapter never sets `tags` |
| language | 346 | 201 | 201 | 0 | **145** | ComicInfo `<Language>` dropped (`comic_info.rs:90-104`); archive adapter never sets `language` |
| cover | 861 | 776 | 776 | 0 | **85** | CBR/RAR has no scan-time cover (`archives/mod.rs:315-325`, `scan.rs:505-522`) |
| page_count | 661 | 661 | 661 | 0 | 0 | — |
| chapter_count | 201 | 201 | 201 | 0 | 0 | — |

"wrong value" for series = the 3 works whose container series disagrees with the folder-canonical expected title (Konosuba short variant, Konosuba `…World` variant, Re:IF). Current distinct series titles in the DB: **13** (12 after trailing-`!` normalization) vs. **77** expected; and the 13 `series` rows have no author/summary/cover.

### 8.4 Ranked gap hypotheses (what to fix first)

| # | Gap | Impact on this collection | Where |
|---|---|---:|---|
| **G1** | No folder-derived series fallback | 504 works get `series_id = NULL`, 3 more land under a variant title; DB shows 13 vs. 77 series → whole-library grouping is unusable | `scanner`/`server/admin/scan.rs:491-504`; add folder-series derivation (series folder rules §5.1) near extraction or in the catalog |
| **G2** | No filename-derived volume/number fallback | 447 works get `series_order = NULL` | `formats/archives/mod.rs:297-313` (title/order), `server/admin/scan.rs:478-528`; add `Vol./Volume/vNN/Chapter/Capítulo/Ch./bare-number/[Caps.]` extraction (§5.2) |
| **G3** | ComicInfo `<Genre>` (and `<Tags>`) not parsed | 187 works lose all tags (current tags 59 vs. 246) | `formats/archives/comic_info.rs:5-18`, `:90-104`; `formats/archives/mod.rs:305-314` should set `work.tags` |
| **G4** | ComicInfo `<Language>` not parsed | 145 works lose `language` (current 201 vs. 346) | same two places: add field + copy to `work.language` |
| **G5** | CBR/RAR covers absent at scan | 85/862 (9.9 %) works have no cover; cover acceptance 90 % < 95 % target | `formats/archives/mod.rs:315-325` + `scan.rs:505-522`; either unpack the first page for RAR at scan time (the page path already knows how, `archives/mod.rs:333-380`) or add a first-served-page cover fallback in the scan writer |
| **G6** | Raw-stem fallback titles | 276 titles show release tags/underscores/parentheses (`The Boxer 001 (2020) (Digital) (YameteOnii-sama)`, `Blood on the Tracks v01 (…)(LuCaZ)`, `Vol. 81 [Caps…]`) | `formats/archives/mod.rs:497-502` + `scan.rs:478-485`; implement the deterministic cleaner (§5.3) or move fallback title derivation into the scanner (needs folder context for series prefix) |
| **G7** | ComicInfo fields with no schema column | `Count` (213), `Year` (110), `Publisher` (145), `Manga`/RTL (213, incl 145 `YesAndRightToLeft`), credits 145 — dropped | `migrations_library/0001_init.sql:71-103`; needs a new migration + `InspectedWork`/`WorkWrite` fields + adapter parsing. Not required for A1–A18, but important for a "full-featured" library (year, publisher, RTL manga reading direction) |
| **G8** | Series rows never enriched | all 77 expected series would be title-only: `series.author`, `series.summary`, `series.cover_id` stay NULL even where work metadata exists (e.g. Tokyo Ghoul's 145 works all declare `Sui Ishida`) | `server/admin/write.rs:280-311` (INSERT writes NULL); could aggregate from works/cover |
| **G9** | CBR `ComicInfo.xml` never probed | latent: 0 such files here; if any appear, CBR loses title/series/author/order | `formats/archives/probes.rs:70-88` (add `unrar p` like the page read path) |
| **G10** | EPUB first-image cover fallback missing when no cover is declared | 1 EPUB (Tsugihagu) has images but no cover; adapter returns `cover = None` | `formats/epub/opf.rs:109-146` + `book.rs:88`; optional |
| **G11** | `tags >128 chars` dropped and `kind='genre'` hard-coded | 1 book tag dropped (291-char soft-hyphen subject); Magazine/article genres not distinguishable | `server/admin/write.rs:241-249` (cap is intentional; document it) |

### 8.5 Expected failure modes when scanning moontier today

Concretely, a fresh scan with HEAD `abd75d1` is expected to produce:

* `works` = 862 rows, correct per-library/format counts (A1/A2 pass);
* scan report discovered 908, changed 908, updated 862, non_media 0, errors 0 (A3 pass; the 46 loose raster files are skipped as `RasterImage`, not counted as `non_media`);
* `series_id IS NULL` for **507** works (G1): 504 that need folder fallback + the 3 standalone books/article; additionally 3 works are grouped under a non-canonical container title (Konosuba variants, Re:IF). **13** series rows (vs. 77), all with `author/summary/cover_id = NULL`;
* `series_order IS NULL` for **447** works (G2);
* tags on 59 works (vs. 246, G3); language on 201 (vs. 346, G4);
* covers on 776 works (vs. 861, G5) — every one of the 85 CBRs has `cover_id NULL`;
* **276** noisy raw-stem titles (G6);
* all page/chapter counts correct (A14/A15 pass);
* books/articles catalogued as standalone (`series_id NULL`, expected) and no raster/script/sqlite files in the catalog (A16 pass);
* the two ZIP-magic `.cbr` files catalogued as `cbz` and readable (magic classification already correct; cover works because the ZIP backend reads the first page).

### 8.6 Scan cost expectations (useful for the real-library test)

862 metadata probes: 530 ZIP central directories + 85 RAR listings + 46 PDFs (MuPDF page-1) + 201 EPUB OPF/nav reads. Extraction also processes covers (530 CBZ + 46 PDF + 200 EPUB) and writes **60,471 `chapters` rows** (201 EPUBs: 60,382 novel + 89 book chapters; max 3,001 in `novels/Shadow Slaves/Shadow Slave.epub`), plus 862 `works` and 13 series rows. Solid RAR page reads unpack lazily on first read into the 512 MiB hot cache (`formats/archives/mod.rs:36-49`), so the scan itself does not decompress CBR pages. Total pages never previewed: only cover/first page for CBZ/PDF/EPUB-cover; CBR first pages are not read at scan time today (G5). Expect the scan to be I/O-bound but no single work should trip the T2 caps (largest archive 340 MB, largest EPUB 101 MB, all well below 4 GiB total uncompressed; page entries max 64 MiB).

---

## 9. `ground-truth.json` schema

File: [`docs/moontier/ground-truth.json`](ground-truth.json) — 1,154,874 bytes (~1.15 MB), UTF-8 JSON object. One entry per media file under `works[]`; entries are sorted by path. Paths are **relative to `/home/rplakama/Projects/moontier`**; the app stores absolute canonical paths, so join with the collection root.

### 9.1 Top level

| key | type | meaning |
|---|---|---|
| `schema` | string | `"moontier-ground-truth/1"` |
| `generated_at` | string | ISO-8601 analysis timestamp |
| `description` | string | provenance note |
| `source` | object | `{root, read_only, total_files, media_files, non_media_files, size_bytes, allowed_formats}` |
| `libraries` | object | per library: `{media_type, root, work_count, size_bytes, expected_series_count, formats, total_pages, total_chapters, works_with_series}` |
| `acceptance` | object | machine-readable thresholds (§6): `works_total`, `works_by_library`, `series_total`, `title_*`, `author`, `series_grouped`, `series_title_exact_or_alias`, `series_order`, `cover`, `language`, `summary`, `tags`, `page_count`, `chapter_count`, `non_media_indexed` |
| `totals` | object | global counters (works, expected_series, metadata_declared counts, fallbacks, pages, chapters) |
| `series` | object | `{"mangas": [...], "novels": [...]}` — each entry `{expected_title, source, aliases, folder_paths, work_count, variant_metadata_series, notes}`; `source` ∈ `metadata` \| `folder` \| `folder_merged` |
| `works` | array | **one object per media file** (schema below) |
| `non_media` | array | `{path, ext, reason, size}` for all 50 non-media files; assert these never appear as works |

### 9.2 Per-work entry

| field | type | meaning |
|---|---|---|
| `path` | string | path relative to the collection root (Unicode preserved) |
| `library` | string | `mangas` \| `novels` \| `books` \| `articles` |
| `media_type` | string | `manga` \| `novel` \| `book` |
| `format` | string | **expected** `works.format` (`cbz`/`cbr`/`pdf`/`epub`); content-sniffed, so 2 `.cbr` files are `cbz` (flagged) |
| `size` | number | bytes |
| `filename` | string | basename exactly as on disk |
| `expected` | object | `{title, author, series, series_order, series_order_kind, summary, tags, language, page_count, chapter_count, cover_present}` — `null`/`[]`/`0` when not derivable; `series_order_kind` ∈ `volume` \| `chapter` \| `null` |
| `metadata_source` | string | dominant embedded source: `comicinfo` \| `epub_opf` \| `pdf_info` \| `filename` \| `folder` |
| `sources` | object | **per-field** source for `title, author, series, series_order, summary, tags, language, cover`; values `comicinfo`/`epub_opf`/`pdf_info`/`filename`/`folder`/`first_page`/`embedded`/`not_declared`/`null` |
| `fallback` | object | `{folder_series, folder_series_raw, folder_series_path, filename_volume, filename_number_kind}` — the folder-derived series title and filename-derived number are always recorded separately from `expected` |
| `title_alternatives` | array (optional) | only for fallback titles: `[raw stem, cleaned stem]` — accept either |
| `duplicate_of` | array (optional) | for the 50 JoJolion duplicate-content files: the other file(s) with identical size + chapter range |
| `flags` | array | anomaly/informational flags (§7), e.g. `series_from_folder`, `title_from_filename`, `series_order_from_filename`, `chapter_numbered`, `non_ascii_filename`, `duplicate_content`, `global_volume_numbering`, `pdf_without_embedded_metadata`, … |

`metadata_source` semantics: the highest-precedence **container** that provided any metadata (a CBZ with ComicInfo is `comicinfo` even if its title still falls back to the filename); `filename` means no container metadata at all was available. `pdf_info` is the PDF `/Info` dictionary (an extension of the enum in the task brief; PDFs without `/Title`/`/Author` are `filename`).

### 9.3 Usage examples

```bash
GT=docs/moontier/ground-truth.json
jq '.totals.works, .totals.expected_series' "$GT"                      # 862 77
jq '[.works[].expected.page_count | select(.>0)] | add' "$GT"          # 64333
jq '[.works[] | select(.sources.series=="folder")] | length' "$GT"     # 504
jq '[.works[] | select(.flags|index("duplicate_content"))] | length' "$GT"  # 50
jq '.works[] | select(.path|endswith("Tokyo Ghoul - Capítulo 10 [ShadowCam].cbz"))' "$GT"
jq '[.series.mangas[] | {t:.expected_title, n:.work_count}]' "$GT"
```

Tester loop sketch: for each `works[]` entry, look up the DB row by `fs_path = source.root + "/" + path`; compare fields with the normalization from §6 (whitespace collapse; case-insensitive series/tags; f32 tolerance 1e-3 for `series_order`); treat `null` expected values as "must be NULL or empty"; use `series.aliases` for A8; use `title_alternatives` for A5 fallback works.

---

## 10. Suggested next steps for the test harness (informational)

1. Create four library roots: `mangas/mangas` (manga), `novels` (novel), `books/local` (book), `articles/HQSE` (book) and scan once. Assert A1–A3.
2. Assert A4/A14/A15 (already green today), then A6/A12 (green today) — they protect against regressions.
3. Use `ground-truth.json` as the oracle for A5, A7–A11, A13 (the gaps G1–G6). `series` aliases let a metadata-first implementation pass even where the folder spelling differs.
4. Track the expected scan report (908 discovered, 862 catalogued, 0 non_media, 0 errors) and the expected 60,471 chapter rows; these catch classifier and extraction regressions.
5. Never touch the two `sh.sh` files; never scan (or catalogue) `mangas/thumbnails`, `novels/**/*.jpg|png`, `.archive.sqlite3`, `.py`.
