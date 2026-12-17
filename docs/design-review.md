# Design review of the window (2026-12-13)

The user's ask: «запусти великий ресерч на скілах дизайну і поліруй додаток, поки він не почне виглядати як додаток, а не як купа напханих елементів інтерфейсу». This file is that research: what the window looks like today, measured on screenshots of the real window (Xvfb, 1200×800, a test archive of 36 files), and the plan the polish follows. His standing UI rules hold throughout: familiar, established patterns («не треба вигадувати велосипед»), no extra buttons («не треба пхати мільйон кнопок»), the UI never waits on the core. No feature is removed by the polish.

Skills used: design critique, design system audit, accessibility review (WCAG 2.1 AA), UX copy, frontend design.

## 1. Critique

**First impression.** The eye lands on the header, which holds 15 page buttons wrapped onto two rows with a divider, the brand, and a status line squeezed to the right. It reads as a toolbar of everything, not as an app with a place to start. The content under it starts low and each page looks different.

**Usability.**

| Finding | Severity | Recommendation |
|---|---|---|
| 15 pages as header tabs in two rows; no grouping; the status line is cut | Critical | Move page navigation into the left sidebar (Finder, Photos, Obsidian, Mail all do this), grouped: the archive and its main views first, review pages second, «Пристрій» and «Налаштування» at the bottom. The folder tree stays in the same sidebar below the pages. The header keeps only the brand and the work line. |
| «Пошук»: found files start below the fold; the grid is 2 columns because the detail pane takes half the width; the operator palette is a 200 px column of its own | Critical | Results get the width: palette becomes one compact row under the field; sort, count and «Зберегти зріз» share one row; detail pane narrower. |
| «Усе про файл» groups labels into Місця / Час / Вигляд / Інше | Major | Labels have no types (decision 2026-12-12); show one flat list. |
| The «+» button overlaps buttons and the last grid row | Major | Reserve bottom padding on pages so content scrolls clear of it. |
| «Налаштування» shows «Почати фонову роботу» and «Продовжити» at once for the same thing | Moderate | One button per state. |
| «Журнал» shows raw JSON and ids in the «Дані» column | Moderate | Show it in a readable form (key: value), keep the raw text available. |
| Emoji and glyphs as icons (🗑, 🎙, ✓, ✗, ←, →) next to Lucide icons | Moderate | Lucide icons everywhere, bundled locally. |
| Text token «IMG ×» renders the × inside the «» | Minor | Put the × after the closing quote. |

**Visual hierarchy.** Every page starts with a grey paragraph of explanation before the content; headings are 18 px, barely above body 15 px; cards, groups, panels and chips use slightly different borders and radii, so nothing ranks above anything else.

**What works.** The warm brown accent is the app's own (leather, a chest) and stays. The formula field's tokens are clear. The folder tree is the familiar notes-app pattern. Thumbnails load without blocking. The «Ще…» panel and the speed-dial «+» are familiar patterns.

## 2. Design system audit (style.css, 338 lines)

| Category | Found | Problem |
|---|---|---|
| Border radius | 12 values: 2, 3, 4, 5, 6, 8, 9, 10, 12, 14, 16, 999 px | No scale |
| Font sizes | 11, 12, 13, 14, 15, 17, 18, 22 px; `.small` defined twice (12 and 13) | No scale |
| Accent colours | brown `--accent` plus blue `--blue` for the formula field | Two accents compete |
| Hardcoded colours | `#fff`, `#c88a12`, `#2f7d4f`, `#b23b3b`, `#4f7f39`, `#b0573f`, `#6a8f4e`, `rgba(140,82,40,.12)` | Outside the tokens, no dark-mode variants |
| Chip-like components | `.label`, `.chip`, `.lchip`, `.tok` (6 kinds), `.slice-chip`, `.more-chip`, `.chips button`, `nav.sub button`, `.badge` | Nine looks for one idea |

Tokens adopted by the polish:

- Radius: `--r-s` 6 px (inputs, buttons, small tiles), `--r-m` 10 px (cards, panels), `--r-pill` 999 px (chips).
- Type: 12 / 13 / 15 / 20 px (`--fs-s`, `--fs-m`, base, `--fs-h`), headings 600 weight.
- Spacing: 4 / 8 / 12 / 16 / 24 px.
- One accent: brown. The formula field's labels use the accent too; operators keep their own neutral tone.
- Semantic colours as tokens with dark variants: `--ok`, `--warn`, `--error`.
- One chip component: pill, 1 px border, `--fs-m`; a label chip, a slice chip, a «Ще…» chip and a filter chip differ only by their Lucide icon and state.

## 3. Accessibility (WCAG 2.1 AA)

| Element | Ratio | Needed | Pass |
|---|---|---|---|
| Body text on background | 13.67 | 4.5 | yes |
| Muted text on background | 4.48 | 4.5 | no |
| Muted text on panel | 4.88 | 4.5 | yes |
| White on accent (buttons) | 6.26 | 4.5 | yes |
| Accent on accent-soft (chips) | 4.97 | 4.5 | yes |
| Blue on blue-soft (label tokens) | 4.15 | 4.5 | no |
| Borders (`--line`) on panel | 1.38 | 3.0 (1.4.11) | no |

Fixes: darker muted text; input and card borders at 3:1 or more; label tokens in the accent instead of blue; visible focus ring (`:focus-visible`) on every button, chip and tree row; the sidebar is a `nav` landmark with `aria-current` on the open page.

## 4. UX copy

- Page names stay as they are; they are his words and the docs use them.
- Explanatory paragraphs at the top of pages are kept (they say what nobody else will) but set smaller and lower contrast so the content leads.
- Buttons start with a verb and say what happens; one name per action across pages.
- Empty states say what the page is for and how it fills; «Знайдено 0» keeps its explanation.

## 5. Polish plan, in rounds (each round pushed and screenshotted)

1. **Shell and tokens.** Navigation in the sidebar, grouped; header with brand and work line only; the token scale above; one accent; contrast and focus fixes; content clear of the «+».
2. **Components.** One chip, one card, one button set; Lucide icons instead of emoji and glyphs.
3. **Pages.** «Пошук» layout, file page without label types, «Налаштування» single button per state, readable «Журнал».
4. **Review pass.** Screenshot every page again, fix what still looks out of place.
