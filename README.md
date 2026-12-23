# Trade Data 3.2.0

[Windows enrichment and agent commands](ENRICHMENT.md)

**Upgrade from 3.1** — Sync outstanding mobile edits first. Keep a local backup. Follow the Worker → Windows → Android steps in the setup guide below.

[Cloudflare setup, Android pairing and recovery](cloudflare/README.md)

A Windows desktop app (Rust + egui) that collects import/export trade records from the
Bloomingglobal search site, stores them in a local SQLite database, and lets you explore them offline.

## What it does

* **Collect data** - you fill a form (Import/Export, product, HS code, importer, exporter, countries,
  dates). The app opens its own Chromium window (downloaded on first run), you log in and solve any captcha
  yourself, then it fills the site's search form and walks through every result page (random 2-5 s pause).
  All columns, including the ~84 hidden ones, are saved. A captcha, logout, slow page or network drop pauses
  the run; fix it in the browser and click **Continue** (or **Resume** later from *Saved searches*).
* **Offline search** - keyword search across all columns, per-column filters, sorting, paging, saved filters,
  export to CSV / Excel, record detail with note, tags and star. Type an ID such as `TR-000123` to jump to it.
* **Companies** - one profile per company: aliases, totals, products and HS codes, suppliers / customers,
  countries, monthly value, price trend, notes, tags, contacts, full shipment list.
* **Merge companies** - "ABC" and "AB C" can be merged into one profile. Original spellings stay as aliases,
  every merge can be undone, and the app *suggests* likely duplicates which you confirm one by one.
* **Product / Country / Compare** - rankings, monthly trends, country-to-country flow, price trends and price
  comparison by country and company, unusual-price flags, side-by-side company comparison.
* **Dashboard** - totals, recent searches, charts, data-quality panel, quick search, pending merge suggestions.
* **Settings** - sample rules, delays, backup / restore of the whole database.

## Data cleaning rules

* Blank number -> stored as `0`, blank text -> `N/A`.
* A number only counts as *reported* when it is greater than 0 (the site itself prints `0.00` for missing
  values). Prices are only computed from reported values, and a blank weight never makes a record a sample.
* **Sample / low value** = reported amount below $50, **or** reported weight below 5 kg, **or** a text clue
  (SAMPLE, DHL, COURIER, FEDEX) in exporter / importer / detail, **or** tagged by you. All thresholds and clues
  are editable. Samples are never deleted; they are hidden from totals and charts unless you tick
  *Include samples*.
* **Completeness**: Full (amount, weight, qty and HS code), Partial, Minimal.
* Every record gets an ID `TR-000123`. Every search keeps its own full copy (duplicates are kept).

## Build

```
cargo build --release          # target/release/trade_data_app(.exe)
cargo test --lib               # unit tests
```

GitHub Actions (`.github/workflows/windows.yml`) builds `trade_data_app.exe` on Windows for every push;
download it from the workflow run's *Artifacts*.

Data lives in `%APPDATA%\TradeData\TradeDataApp\data` (database, settings, downloaded Chromium, browser profile).
Set `TDA_DATA_DIR` to use another folder.

## Tests

* `cargo test --lib` - cleaning rules, database, merging and undo, statistics.
* `TDA_CHROMIUM=/path/to/chrome cargo test --test mock_site` - end-to-end run of the scraper (login check, form
  fill, 3 result pages, hidden columns, resume) against a local mock of the results page.
* `cargo run --release --example bench` - speed check with one million records (queries take about 1-1.5 s;
  heavy queries run in the background so the window stays responsive).

## Important: the live site

The page scripts (`assets/state.js`, `assets/extract.js`, `assets/fill.js`) were written against a saved copy
of the website's page and tested against that copy and a mock. They have **not** been run against the live,
logged-in site. If the site changes its form or table, edit `fill.js` (put a copy in the data folder to override
the built-in one) - no recompiling needed. Use the data only as your account's terms of use allow, with the
built-in pauses, and without trying to bypass captchas.

## Version 3 (trade intelligence + CRM)

- **Safe upgrade:** the first launch copies your database to `backup_pre_v3_<time>.sqlite` next to it. New tables and columns are additive.
- **Clean up:** icon toolbar (hover for the label). Normalise units, fill price per kg, fill Incoterm and flag price outliers show a preview and can be undone; the others apply directly.
- **Product groups:** name + HS prefixes + words + exclude words. Press "Assign products", then filter Opportunities and prices by product.
- **Opportunities:** importers ranked 0-100 (relevance 30, activity 25, recency 20, volume 15, supplier opportunity 10) with a one-line reason, plus a price panel (median, quartiles, confidence). The score is a sorting aid, not a probability.
- **CRM:** "+" on a buyer adds a lead. 12 statuses, quick actions (called, emailed, reply, quotation, meeting), follow-ups, a Today box, a timeline and a buyer-intelligence panel (suppliers, price vs market median, ports).
- **People and email:** contact persons per company; "Compose email" opens a pre-filled mail in your default mail app (you press Send there; the app logs it and sets a 3-day follow-up).
- **Home:** four step buttons (Collect, Clean up, Explore, Leads). **Merge:** "Confirm all" merges every suggested pair after one extra confirmation; each merge can be undone.
- **Not yet:** country and product price panels, template editor.
- Prices are observed customs unit values, not supplier quotations. All figures cover only the records you collected.

## Report and Gmail drafting

- **Report:** Data & System > Report. Tick what to include (data summary, logs, search history, features used, settings, system info, optional database copy with contacts removed) and export one `.zip` to share. Logs are in `app.log` in the data folder.
- **Draft in Gmail:** on a CRM lead with a contact email. The app opens Gmail in its own Chromium window (you sign in yourself, in a separate profile) and fills the email. Nothing is sent until you press "Approve and send" in the app; "Save as draft only" and "Cancel" are also there. The steps are in `gmail.js`; a fixed copy in the data folder overrides the built-in one if Gmail changes. Not tested against real Gmail by the developer; Google may refuse sign-in in an automated browser, in which case use "Compose email" (mail app).
