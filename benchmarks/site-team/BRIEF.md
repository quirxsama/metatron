# Site-team benchmark brief - Sable Hollow National Park (fixture v1)

This synthetic brief is the interface authority. Each team receives the
same project data and lead request. Its lead may suggest styling but must
preserve this contract. The orchestration wrapper may differ.

## 1. Exact user prompt

This prompt is included verbatim in the project data for both teams.

```text
Build a responsive field-guide website for Sable Hollow National Park, a fictional place, from the pinned trail data and the interface contract in BRIEF.md (provided with this task).

Your assignment is supplied with this task: one or more of the three files. Create only your assigned file(s) from scratch in the workspace root. Do not create, modify, rename, or delete any other file. The finished site must contain exactly these worker-authored files: index.html, style.css, app.js. Each must be at most 24 KiB (24,576 bytes), including its final newline.

No frameworks, build step, package manager, external fonts, CDN, network requests, or new images. Work offline with the files in the workspace.

The site must work as a static frontend served over local HTTP: a beautiful, editorial home page; a filterable, sortable grid of all 12 trails; a keyboard-accessible detail dialog; a validated trip planner whose saved state survives reload in this browser; trail-safety guidance; and a footer that says the park is fictional. It must be responsive and accessible at 1440x900 and 390x844, with no horizontal scrolling at 320 px.

Follow every required id, class, data attribute, exact string, selector, storage key, and behavior in BRIEF.md. Where the brief leaves a choice, make one clear design decision and keep it consistent. Do not add pages, placeholder features, or unrequested content. Return only your complete file(s), one fenced code block per file. The harness records bytes, digest, and acceptance; do not add notes, a summary, or a claim that anything was tested.
```

Assignment values: exactly one of `index.html`, `style.css`, `app.js` for
each worker in the matched team arms. A separate single-agent reference, if
run, uses `all`; it is not one of the two matched arms. Assignment is dispatch
metadata, not part of the prompt. A worker must not receive any other file's
content, a peer's diff, a peer's implementation, or acceptance output. A lead
turn, if the arm uses one, may restate or allocate this fixed contract; it may
not add requirements, and this brief wins any conflict. A lead turn receives
the same BRIEF and starter, never worker output.

## 2. Product

A public-facing field guide for a fictional national park. It should read like
a considered print guide that happens to be interactive: calm, editorial,
specific, and usable outdoors. It is not a dashboard, a SaaS landing page, or a
photo portfolio.

The audience is a hiker planning a day on a laptop at home and checking the
same page on a phone at a trailhead. Content is fictional but internally
consistent. No real park, person, business, award, or testimonial may be
implied.

## 3. Hard constraints

- Worker-authored files: exactly `index.html`, `style.css`, `app.js`.
- Each worker-authored file: `1 <= bytes <= 24,576`, including the final
  newline. The harness may add one newline after validating a returned block;
  aim for at most 24,000 bytes to leave headroom.
- UTF-8, LF line endings, no BOM. ASCII is not required.
- No dependencies, package manager, build step, bundler, preprocessor,
  framework, polyfill, service worker, or module loader.
- No network requests at runtime. No external fonts, stylesheets, scripts,
  images, analytics, embeds, or `@import`.
- No new files, directories, symlinks, or edits to pinned starter files.
- No inline `<style>` elements, `style="..."` attributes, inline `<script>`
  bodies, `javascript:` URLs, or `on*=` event attributes.
- No hidden duplicate DOM written only to satisfy selectors. What a test reads
  must be what a person sees.
- Workers must not run, read, or copy an acceptance harness. The contract is
  public; there is no reference solution.
- Do not link to `BRIEF.md` or include it in the delivered site.

## 4. Workspace and load order

The task workspace contains the seven site files below plus `BRIEF.md`.
`BRIEF.md` is read-only context and is not part of the delivered site. The
delivered site directory contains exactly the seven files:

```text
trails.js           pinned data
emblem.svg          pinned decorative asset
hero-ridge.svg      pinned decorative asset
contours.svg        pinned decorative asset
index.html          worker-authored
style.css           worker-authored
app.js              worker-authored
```

`BRIEF.md` stays outside the delivered site directory.

Serve the directory over local HTTP, for example
`python3 -m http.server 8765 --bind 127.0.0.1`. Do not evaluate from `file://`;
storage behavior differs.

`index.html` must contain, in this order:

```html
<link rel="stylesheet" href="style.css">
<script src="trails.js" defer></script>
<script src="app.js" defer></script>
```

`lang="en"` on `<html>`, `<meta charset="utf-8">` first, and a viewport meta
with `width=device-width, initial-scale=1`. The three pinned assets are
optional to use, and only with relative paths. A favicon, if present, must use
`emblem.svg`.

## 5. Pinned data contract

`trails.js` defines `window.SABLE_TRAILS`, an array of 12 records. Treat it as
read-only. Copy it before sorting; never mutate the array or its objects. If it
is missing, empty, or malformed, render the empty state and count
`0 of 12 trails`; do not throw.

Record schema:

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Unique kebab-case key |
| `name` | string | Display name |
| `region` | string | Park region |
| `difficulty` | `easy` \| `moderate` \| `hard` | Difficulty key |
| `type` | `loop` \| `out-and-back` \| `point-to-point` | Route type key |
| `distanceKm` | number | One decimal display |
| `elevationGainM` | integer | Metres of ascent |
| `duration` | string | Typical time range |
| `season` | string | Best season |
| `accessible` | boolean | Wheelchair-accessible route |
| `dogFriendly` | boolean | Dogs allowed on leash |
| `summary` | string | One-sentence card and detail lede |
| `highlights` | string[3] | Detail list |
| `hazards` | string[2-3] | Detail list |
| `facilities` | string[3] | Detail list |

The 12 records, in curated (default) order:

| id | Name | Difficulty | Type | Accessible |
|---|---|---|---|---|
| `alder-creek-loop` | Alder Creek Loop | easy | loop | yes |
| `silver-creek-falls` | Silver Creek Falls | moderate | out-and-back | no |
| `kestrel-ridge` | Kestrel Ridge | moderate | loop | no |
| `granite-crown` | Granite Crown | hard | out-and-back | no |
| `fernbank-boardwalk` | Fernbank Boardwalk | easy | loop | yes |
| `larkspur-basin` | Larkspur Basin | moderate | loop | no |
| `juniper-draw` | Juniper Draw | moderate | out-and-back | no |
| `meadowlark-rim` | Meadowlark Rim | easy | point-to-point | no |
| `cedar-saddle` | Cedar Saddle | moderate | point-to-point | no |
| `hollow-ridge-traverse` | Hollow Ridge Traverse | hard | point-to-point | no |
| `ravens-tooth` | Raven's Tooth | hard | out-and-back | no |
| `ember-pass-traverse` | Ember Pass Traverse | hard | point-to-point | no |

Fixed counts used by acceptance: 3 easy, 5 moderate, 4 hard; 4 loops, 4
out-and-back, 4 point-to-point; 2 accessible; 5 dog-friendly.

Display labels and formats:

| Value | Label |
|---|---|
| `easy` | `Easy` |
| `moderate` | `Moderate` |
| `hard` | `Hard` |
| `loop` | `Loop` |
| `out-and-back` | `Out and back` |
| `point-to-point` | `Point to point` |

- Distance: `distanceKm.toFixed(1)` followed by a space and `km`.
- Ascent: `elevationGainM` as an integer followed by a space and `m`, with no
  thousands separator (`1050 m`).
- `duration` and `season`: render verbatim from data. Do not retype, normalize,
  or swap hyphens.
- Do not translate data or labels.

## 6. Document and DOM contract

Required landmarks: one `<header>`, one `<nav aria-label="Primary">`, one
`<main id="main" tabindex="-1">`, one `<footer>`. The skip link is the first
focusable element: `<a class="skip-link" href="#main">Skip to content</a>`.

The document title is exactly `Sable Hollow National Park · Field Guide`.
The page has exactly one `<h1>`, with id `hero-title` and text
`Sable Hollow National Park`. Heading levels must not skip. Required section
headings are `<h2>` with ids `stats-title`, `trails-title`, `planner-title`,
and `safety-title`.

Required IDs and semantics:

| Selector | Requirement |
|---|---|
| `#main` | Main landmark, `tabindex="-1"`, skip-link target |
| `#park-stats` | Four stat items; test ids below |
| `[data-testid="stat-trails"]` | Visible value exactly `12` |
| `[data-testid="stat-difficulty"]` | Visible value exactly `3` |
| `[data-testid="stat-distance"]` | Visible value exactly `148 km` |
| `[data-testid="stat-centres"]` | Visible value exactly `2` |
| `#trail-filters` | `<form>` with `aria-label="Filter trails"` |
| `#filter-search` | `type="search"`, `name="q"`, label `Search trails` |
| `#filter-difficulty` | Select, `name="difficulty"`, options below |
| `#filter-type` | Select, `name="type"`, options below |
| `#filter-sort` | Select, `name="sort"`, options below |
| `#filter-accessible` | Checkbox, `name="accessible"`, label `Wheelchair-accessible only` |
| `#filter-reset` | `type="button"`, text `Reset filters` |
| `#trail-count` | `<p>` with `aria-live="polite"`, initial text `12 of 12 trails` |
| `#trail-grid` | `<ul role="list">`, initially empty; JS renders cards |
| `#trail-empty` | `<p>` with `hidden`, exact text below |
| `#trail-dialog` | `<dialog aria-labelledby="trail-dialog-title">` |
| `#trail-dialog-close` | Button, `data-testid="dialog-close"`, visible `Close`, `aria-label="Close trail details"` |
| `#trail-detail` | Container for generated detail markup |
| `#planner-form` | `<form>`, `data-state="idle"` initially |
| `#planner-trail` | Select, `name="trailId"`, `required`, options populated by JS |
| `#planner-name` | Input, `type="text"`, `name="name"`, `required`, `maxlength="60"`, `autocomplete="name"` |
| `#planner-date` | Input, `type="date"`, `name="date"`, `required` |
| `#planner-party` | Input, `type="number"`, `name="party"`, `min="1"`, `max="12"`, `step="1"`, `value="2"`, `required` |
| `#planner-notes` | Textarea, `name="notes"`, `maxlength="280"`, rows 3 |
| `#planner-status` | `<p role="status" aria-live="polite">`, starts empty |
| `#planner-saved` | `<div data-testid="saved-plan" hidden>` |
| `#planner-clear` | `type="button"`, text `Clear saved plan` |
| `#safety` | Safety section with at least three `<article>` cards |

The `#trails` and `#planner` section containers are the remaining primary-nav
targets; both must exist with those exact ids.

Filter option values and exact labels:

| Select | Options (`value` -> label) |
|---|---|
| Difficulty | `` -> `All difficulties`; `easy` -> `Easy`; `moderate` -> `Moderate`; `hard` -> `Hard` |
| Type | `` -> `All types`; `loop` -> `Loop`; `out-and-back` -> `Out and back`; `point-to-point` -> `Point to point` |
| Sort | `curated` -> `Curated order`; `name` -> `Name (A-Z)`; `distance` -> `Distance (shortest)`; `elevation` -> `Elevation gain (least)` |

Every form control has a programmatically associated `<label>`. No control is
identified only by placeholder text. `#filter-reset` and `#planner-clear` are
`type="button"`.

## 7. Rendered markup contract

`app.js` renders one `<li>` per visible trail into `#trail-grid`. Required card
shape (attributes and classes are contractual; extra wrappers are allowed only
inside the card if they do not change the selectors or text):

```html
<li class="trail-card" data-testid="trail-card"
    data-trail-id="{id}" data-difficulty="{difficulty}"
    data-accessible="{true|false}">
  <article class="trail-card__inner">
    <p class="trail-card__region">{region}</p>
    <p class="trail-card__badges">
      <span class="badge badge--{difficulty}" data-testid="trail-difficulty">{Difficulty}</span>
      <span class="badge badge--accessible">Accessible</span> <!-- only if true -->
      <span class="badge badge--dogs">Dogs welcome</span>     <!-- only if true -->
    </p>
    <h3 class="trail-card__name">
      <button class="trail-card__open" type="button" data-testid="trail-open"
              aria-haspopup="dialog" aria-controls="trail-dialog">{name}</button>
    </h3>
    <p class="trail-card__summary">{summary}</p>
    <dl class="trail-card__stats">
      <div class="trail-card__stat"><dt>Distance</dt><dd>{n.n} km</dd></div>
      <div class="trail-card__stat"><dt>Ascent</dt><dd>{n} m</dd></div>
      <div class="trail-card__stat"><dt>Time</dt><dd>{duration}</dd></div>
    </dl>
    <p class="trail-card__type">{typeLabel} · {season}</p>
  </article>
</li>
```

The separator in `trail-card__type` is one space, U+00B7, one space. The card
button's accessible name is exactly the trail name; do not add "View" or
"details" to it. The order of badges is difficulty, accessible, dogs.

The detail markup rendered into `#trail-detail` must include:

```html
<div class="trail-detail" data-testid="trail-detail">
  <p class="trail-detail__region">{region}</p>
  <h2 class="trail-detail__title" id="trail-dialog-title">{name}</h2>
  <p class="trail-detail__summary">{summary}</p>
  <dl class="trail-detail__facts">
    <!-- six div/dt/dd pairs, in this order: -->
    Difficulty / Distance / Ascent / Time / Type / Best season
  </dl>
  <div class="trail-detail__columns">
    <section><h3>Highlights</h3><ul>...</ul></section>
    <section><h3>Hazards</h3><ul>...</ul></section>
    <section><h3>Facilities</h3><ul>...</ul></section>
  </div>
  <p class="trail-detail__access">{access line}</p>
  <button class="button button--primary" type="button"
          data-testid="plan-this-trail" data-trail-id="{id}">Plan this hike</button>
</div>
```

Access line: `Wheelchair-accessible route.` or `Not wheelchair-accessible.`,
followed by one space, then `Dogs welcome on leash.` or `No dogs on this
trail.` The six fact values use the same labels and formats as cards; Type uses
the type label; Best season uses `season` verbatim.

All text from data and all user-entered text is inserted with text nodes,
`.value`, or `.textContent`. Never interpolate a trail field or form value into
`innerHTML`. This is required: the planner name is untrusted.

Exactly one element with id `trail-dialog-title` may exist at a time. A closed
shell may include a placeholder `<h2 id="trail-dialog-title">`; rendering must
replace it rather than duplicate it. The dialog's accessible name must resolve
whenever the dialog is open.

## 8. Behavior contract

### 8.1 Render, filter, sort

- On load, restore filters (8.3), then render.
- Default filters: `q` empty, difficulty empty, type empty, sort `curated`,
  accessible unchecked. Default result is all 12 cards in `SABLE_TRAILS` order.
- Search is a case-insensitive substring over `name`, `region`, and `summary`
  only. Trim surrounding whitespace. Do not search highlights, hazards, or
  facilities.
- Difficulty and type are exact matches. `accessible` keeps only records whose
  `accessible` is exactly `true`.
- Filters combine with AND.
- Sort values:
  - `curated`: data order.
  - `name`: ascending `localeCompare` with `"en"`.
  - `distance`: ascending `distanceKm`.
  - `elevation`: ascending `elevationGainM`.
  - Ties break by ascending name with `localeCompare("en")`.
- Update on `input` and `change` without a debounce or animation delay. Multiple
  updates for one interaction are harmless.
- Count text is exactly `{visible} of 12 trails`, including `0 of 12 trails`.
- With zero results, set `#trail-grid.hidden = true`, show `#trail-empty`, and
  use its exact text:
  `No trails match these filters. Try widening your search.`
- With results, hide `#trail-empty` and show the grid.
- Do not reorder or mutate `SABLE_TRAILS`.

### 8.2 Dialog

- Clicking `[data-testid="trail-open"]` renders that trail's detail, sets the
  dialog title before opening, calls `showModal()`, then focuses
  `#trail-dialog-close`.
- Close by the close button, Escape (native), or a click on the dialog backdrop
  (the event target is `#trail-dialog` itself).
- On close, return focus to the card button that opened it, unless the close
  was caused by "Plan this hike".
- Clicking `[data-testid="plan-this-trail"]` closes the dialog, sets
  `#planner-trail` to its `data-trail-id`, scrolls `#planner` into view, and
  focuses `#planner-name`. Respect reduced motion for the scroll.
- Do not navigate, change the URL, or open a new window.

### 8.3 Filter persistence

Storage key: `sable.fieldguide.filters.v1`.

```json
{"v":1,"q":"","difficulty":"","type":"","sort":"curated","accessible":false}
```

- Read once at startup. Accept only a JSON object with `v === 1`, string `q`,
  `difficulty` equal to `""` or one of `easy`/`moderate`/`hard`, `type` equal
  to `""` or one of the three type keys, one of the four sort values, and
  boolean `accessible`. If invalid, remove the key and use defaults.
- Apply the restored values to the controls and the rendered list on load.
- Write the current object on every filter change.
- `#filter-reset` clears the controls to defaults, removes the key, re-renders,
  and does not write a replacement object.
- Wrap storage access in `try`/`catch`; a storage failure must not break the
  page. Do not use cookies, `sessionStorage`, IndexedDB, or the URL.

### 8.4 Planner and its persistence

Storage key: `sable.fieldguide.planner.v1`.

```json
{"v":1,"trailId":"granite-crown","name":"Ada Lovelace","date":"2099-06-12",
 "party":3,"notes":"Early start.","savedAt":"2026-12-13T00:00:00.000Z"}
```

- Populate `#planner-trail` with all 12 options in curated order
  (`value=id`, text=name) and select the first. `#planner-date.min` is today's
  local date in `YYYY-MM-DD`.
- Read the key once at startup. Accept only `v === 1`, a known `trailId`, a
  non-empty trimmed `name` of at most 60 characters, a valid `date` that is not
  before today (compare local calendar dates, not UTC instants), an integer
  `party` from 1 to 12, a string `notes` of at most 280 characters, and a
  string `savedAt`. If invalid, remove the key and leave the form in the idle
  state.
- If valid, fill the fields, show `#planner-saved`, set
  `#planner-form[data-state="restored"]`, and set `#planner-status` to exactly
  `Saved plan restored from this device.`
- `#planner-saved` text is exactly `{trail name} · {date} · party of {party}`.
  Example: `Granite Crown · 2099-06-12 · party of 3`. Use the ISO `date` value
  and the integer party; do not localize.
- On valid submit, prevent the page from navigating, save the trimmed values,
  set `data-state="saved"`, set status to exactly
  `Plan saved on this device.`, show the saved summary, and set `savedAt` with
  `new Date().toISOString()`.
- Saving is the only write on submit. Typing alone never writes; a reload
  discards unsaved edits.
- If the custom date check fails, set status to exactly
  `Please check the highlighted fields.` and call `reportValidity()` without
  writing storage. Native `required`, `min`, `max`, and `maxlength` handle the
  other constraints; do not disable native validation with `novalidate`.
- `#planner-clear` removes the key, resets the form (trail to the first record,
  name/date/notes empty, party `2`), hides `#planner-saved`, sets
  `data-state="idle"`, and sets status to exactly `Saved plan cleared.`
- If storage write fails, keep the on-screen state and set status to exactly
  `Plan saved for this session only.` Do not throw.
- If storage read throws, treat it as idle.

## 9. Content requirements

- Visible text is English, specific, and free of lorem ipsum, `TODO`, fake
  awards, fake reviews, and placeholder names.
- Hero: one `<h1>`, one short lede (25-45 words), and a primary link
  `Explore the trails` to `#trails`.
- Primary navigation labels: `Trails`, `Plan a hike`, `Safety`, linking to
  `#trails`, `#planner`, `#safety`.
- Stats: exactly the four values from section 6, with these labels in order:
  `Mapped trails`, `Difficulty levels`, `Of maintained trail`,
  `Visitor centres`.
- Trails section: `<h2 id="trails-title">Find your trail</h2>` and a one- or
  two-sentence introduction.
- Planner section: `<h2 id="planner-title">Plan a hike</h2>` and a short
  explanation that the plan stays in this browser.
- Safety section: `<h2 id="safety-title">Trail safety</h2>`, at least three
  `<article>` cards. Cover weather, water/route-finding, and telling someone
  your plan. Include exactly this emergency line, with `tel:` links on the two
  numbers:
  `Emergency: call 911. Park dispatch: +1 555 0100.`
  Link targets are `tel:911` and `tel:+15550100`. The dispatch number is
  fictional; do not present it as a real service.
- Footer must contain these exact sentences:
  - `Sable Hollow National Park is a fictional place, created for a web design exercise.`
  - `Trail data is illustrative. Check current conditions before hiking.`
  - `No accounts, no tracking, no cookies. Your plan stays in this browser.`
- Do not claim that any check or test was run.

## 10. Visual and accessibility direction

Design like an independent field guide, not an AI landing page:

- Warm paper, deep pine, lichen, and one clay accent. Suggested starting
  palette: `#f7f2e7` paper, `#173f35` pine, `#6f8b77` lichen, `#b4552d` clay,
  `#1c1a17` ink. You own the final values; contrast is mandatory.
- Display serif plus a humanist sans, both from system stacks. No webfonts.
  Suggested: `ui-serif, Georgia, "Iowan Old Style", "Palatino Linotype", serif`
  and `ui-sans-serif, system-ui, "Segoe UI", sans-serif`.
- Generous margins, a visible grid, hairline rules, restrained radii. Avoid
  gradient-everything, glassmorphism, floating orbs, emoji icons, and three
  identical feature cards with generic icons.
- Use the pinned artwork if it helps: `hero-ridge.svg` as a hero image,
  `contours.svg` as a low-contrast background, `emblem.svg` as a mark. Do not
  stretch, recolor beyond a tasteful overlay, or duplicate it decoratively.
- Layout: 3 columns at 1024 px and above, 2 at 640-1023 px, 1 below 640 px.
  The page must not scroll horizontally at 320 px, with the dialog open or
  closed.
- Touch: form controls, nav links, primary/reset/clear buttons, the dialog
  close button, and "Plan this hike" are at least 44x44 CSS px. Card title
  buttons and other interactive text are at least 24x24 CSS px.
- WCAG 2.2 AA: 4.5:1 body text, 3:1 large text and UI boundaries, visible
  focus (`:focus-visible`, at least 2 px, offset, non-transparent), labels,
  landmarks, one h1, no skipped heading levels, and no color-only meaning.
  Difficulty always has its text label.
- Dialog: native `<dialog>`, `::backdrop` styling, accessible name from the
  generated title, visible close control, focus moved in and returned.
- Live regions: `#trail-count` and `#planner-status`. Do not announce on every
  keystroke through a second region; the count is the one live filter summary.
- Motion: short and purposeful. Include
  `@media (prefers-reduced-motion: reduce)` and disable non-essential
  transitions/animations and smooth scrolling under it.
- Forms: visible focus, error/valid states, 16 px minimum computed font size on
  inputs to avoid mobile zoom, and no layout jump when status text appears.
- Images: every `<img>` has an `alt` attribute; decorative images use
  `alt=""`. Inline decorative SVG uses `aria-hidden="true"` and
  `focusable="false"`.
- Dark mode is optional. If implemented, both schemes must pass the same
  contrast and focus checks. Do not implement a theme toggle.

## 11. Handoff contract

Workers return only the complete file(s), one fenced code block per file, with
no prose. The harness extracts the blocks, rejects NUL bytes, rejects more than
24,576 bytes per file before its normalization newline, writes the files, and
computes one record per file:

```json
{
  "assignment": "index.html",
  "file": "index.html",
  "bytes": 0,
  "sha256": "",
  "reply_sha256": "",
  "contract_deviations": [],
  "review": {"accepted": null, "reason": ""}
}
```

Rules:

- Each team worker delivers one file; a solo worker delivers three files and
  three records.
- The integrator copies the delivered files into a fresh starter tree. It does
  not edit, format, concatenate, patch, or "fix" a worker file. An integrator
  edit invalidates that arm.
- A missing, oversized, non-UTF-8, extra-file, or pinned-file change is a
  scope violation. Do not silently drop it.
- The independent reviewer judges only the assigned file against this brief,
  not missing siblings. Review is recorded, not substituted for machine
  acceptance.

## 12. Definition of done

`index.html`

- Complete shell, copy, filters, dialog shell, planner form, safety content,
  footer; no trail cards.
- Correct ids, labels, option sets, attributes, load order, exact strings.

`style.css`

- Complete visual system, responsive layout, card/detail/dialog/forms/states,
  focus, reduced motion, both target viewports, no external assets.
- No content that belongs in HTML.

`app.js`

- Renders all 12, filters, sorts, counts, empty state, dialog, planner
  validation, both storage keys, focus return, reduced-motion scroll, safe text
  insertion.
- No network, no dependency, no mutation of pinned data.

A site passes only when all three files are present, individually within the
size cap, contract-compliant, and mutually compatible in one starter tree.

## 13. Known limitations

- The contract is public by design so independent files can compose. This
  measures contract comprehension and integration, not discovery.
- There is no reference site. Machine acceptance covers structure and
  behavior, not taste. Beauty is scored separately and subjectively.
- Browser acceptance targets current Chromium at two viewports. Other engines,
  real screen readers, real devices, print, and extreme zoom are not covered
  unless the operator adds them.
- localStorage is tested through one origin over local HTTP; private-mode and
  quota failures are handled defensively but not exhaustively simulated.
- The 24 KiB cap forces tradeoffs. This is a benchmark fixture, not production
  software, and it is not a template for a real park.
- The three-way split tests a fixed interface, not open-ended collaboration.
  Both matched arms carry the same handoff contract; the orchestration plane
  differs. A single-agent reference is a separate configuration. Neither
  result alone supports a general productivity claim.
