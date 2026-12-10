// PR-78 / session 101 — closed-vocab ERP module registry, organized
// by USAGE FREQUENCY into two AREAS (ADR-0041 §1):
//
//   - "operational" — the daily-driver workflow. Today: Invoicing.
//                     Future: Inventory, Accounting, Procurement.
//                     Front-and-center: the operator lives here all
//                     day.
//   - "maintenance" — master-data + settings, deliberately ONE
//                     LEVEL REMOVED from the operational nav so it
//                     does not clutter the day-to-day. Today: Master
//                     Data (Partners), Settings (Tenant, NAV
//                     credentials). Future: products, price lists,
//                     tax-rate templates. Accessed intentionally via
//                     the topbar's gear affordance, not co-listed
//                     with operational modules.
//
// This module is intentionally pure-data + a small set of lookup
// helpers. No DOM, no Svelte, no fetch. The chrome in App.svelte
// consumes `MODULES` + `modulesInArea` to render the area-scoped
// sidebar and uses `moduleForRoute` to derive the active area + the
// parent-module-of-the-active-route.
//
// Pinned by `erp-modules.test.ts`.

import type { AppRoute } from "./router";

/** Closed-vocab union of usage-frequency areas (ADR-0041 §1).
 * Two-tier separation: operational = daily driver, maintenance =
 * configuration + master data. The chrome shows ONE area at a time;
 * an explicit topbar affordance swaps between them. */
export type ErpArea = "operational" | "maintenance";

/** Closed-vocab union of every known ERP module id. Lifts to a Rust
 * `enum ErpModule` when the backend cut lands (PR-79+ per ADR-0041
 * §5); the string forms here MUST match the future Rust variant
 * snake/kebab names so backend route namespacing (`/api/<module-id>/...`)
 * mirrors the SPA chrome's grouping. CLAUDE.md rule 7 — deny-default:
 * a new module is an explicit one-line widening here, not a silent
 * fall-through. */
export type ErpModuleId =
  | "invoicing"
  | "statistics"
  | "production"
  // S424 / session-424 — cross-domain audit-activity log. Operational
  // area (daily-useful forensic tool); its single route is the whole-
  // ledger filterable view.
  | "audit"
  // S426 / ADR-0082 — DB snapshot + restore operations. Operational area
  // (high-stakes recovery tool); list + snapshot-now + guarded restore.
  | "snapshots"
  // S429 — closed-loop calibration. Operational area; read-only per-family
  // coefficient + samples + skips ([[trust-code-not-operator]]).
  | "calibration"
  // S432 — material traceability. Operational area; operator chain-of-
  // custody lookup by material id / heat lot (no dashboard tile).
  | "material-traceability"
  // S439 — defense quality management (NCR + CAPA). Operational area;
  // non-conformance reports + corrective/preventive actions + open-NCR
  // shipment gate. Single route (the NCR list with in-page detail).
  | "quality"
  // S440 — procurement (purchase orders). Operational area; AVL-gated PO
  // create + receiving that auto-creates NCRs on failed inspection.
  | "purchasing"
  // D-09 — DFARS 252.204-7012 cyber-incident reporting. Operational area;
  // the operator intake for declaring a detected cyber incident (the 72h
  // reporting clock starts server-side when CDI or OCS is affected).
  | "compliance"
  | "master-data"
  | "settings"
  // S267 / PR-256 — auto-quoting engine tunables. Maintenance-area
  // module sibling to Settings; the four quoting-engine tunable
  // tables (complexity rules / tolerance multipliers / parameters /
  // stock adjustments) live here as one sub-nav so the operator
  // does not have to hunt for them inside Settings.
  | "quoting"
  // S281 / PR-266 — storefront email-relay (ADR-0007). Maintenance-
  // area module owning the queue-inspector route.
  | "email-relay";

/** A route reference inside a module. `id` is the typed `AppRoute`
 * slug (the router's closed vocab); `label` is the chrome's display
 * string for the sidenav row. Today labels stay English to match
 * the existing flat sidebar (PR-53 / session-73).
 *
 * PR-87 / session-112 — `hidden` marks a sub-page that BELONGS to the
 * module (so `areaForRoute` resolves it and the area chrome stays
 * correct on deep-link) but is NOT rendered as a sidebar row. The
 * full-page IssueInvoice form (`invoices-new`) is reached via the
 * "+ New invoice" action on the list, not via a sidebar item — adding
 * a sidebar row would clutter the operational nav with an action the
 * operator already has one click away inside the daily-driver list.
 * Deep-link + browser-back still work because the route is registered
 * and the page chrome still mounts. */
export interface ErpRouteRef {
  id: AppRoute;
  label: string;
  hidden?: boolean;
}

/** A registered ERP module. See ADR-0041 §1 + §2 for the per-field
 * contract. `area` decides whether the module appears in the
 * operational sidebar or behind the maintenance gear. `glyph` is a
 * single printable Unicode mark; no icon-library dependency by
 * design (CLAUDE.md rule 2). */
export interface ErpModule {
  id: ErpModuleId;
  area: ErpArea;
  label_hu: string;
  label_en: string;
  glyph: string;
  routes: ErpRouteRef[];
}

/** Display title for each area, used by the chrome (sidebar
 * section caption, gear-button label, "back to ..." link text). */
export const AREA_LABELS: Record<ErpArea, { hu: string; en: string }> = {
  operational: { hu: "Munka", en: "Operational" },
  maintenance: { hu: "Karbantartás", en: "Maintenance" },
};

/** The registry. Order is the display order in the sidebar within
 * each area (top to bottom). Within operational: Invoicing only
 * today. Within maintenance: Master Data (referenced from invoicing)
 * before Settings (operator-rare-touch). Each module's `routes`
 * order is the display order within that module's sub-list.
 *
 * Adding a module: extend `ErpModuleId` above, add the entry here
 * with the chosen `area`. The route-coverage pin in
 * `erp-modules.test.ts` will fail loudly if a new `AppRoute` was
 * added without a registry home. */
export const MODULES: ErpModule[] = [
  {
    id: "invoicing",
    area: "operational",
    label_hu: "Számlázás",
    label_en: "Invoicing",
    glyph: "§",
    // PR-87 / session-112 — `invoices-new` is the full-page issuance
    // form (pre-PR-87 it was a `<dialog>` modal mounted inside
    // InvoiceList; PR-86 enlarged the modal which Ervin declined, this
    // PR finishes the container swap). It is REGISTERED under Invoicing
    // so `areaForRoute("invoices-new") === "operational"` and the
    // chrome stays in the operational area on deep-link / back-from-
    // form. It is MARKED `hidden: true` so the sidebar doesn't render a
    // second "New invoice" row beside "Invoices" — the action is
    // reached via the "+ New invoice" button on the list (one click,
    // contextual) and via deep link / browser back.
    routes: [
      { id: "invoices", label: "Invoices" },
      { id: "invoices-new", label: "New invoice", hidden: true },
    ],
  },
  // S225 / PR-221 — financial-statistics dashboard. Operational area
  // (daily-driver visibility into revenue / VAT / receivables /
  // payables); separate module from Invoicing so the sidebar reads as
  // "what to do" (Invoicing) vs "what's happened" (Statistics).
  {
    id: "statistics",
    area: "operational",
    // S262 / PR-251 — relabelled "Statisztika / Statistics" → "Pénzügyek
    // / Finance" as the dashboard grew from a stats read-out into the
    // operator's day-to-day financial cockpit (AR/AP aging, currency
    // split, custom ranges). The route SLUG stays `statistics` so
    // existing deep-links / bookmarks / the hygiene click-through tests
    // keep resolving (surgical — relabel only, no slug churn).
    label_hu: "Pénzügyek",
    label_en: "Finance",
    glyph: "∑",
    routes: [{ id: "statistics", label: "Pénzügyi áttekintő" }],
  },
  // S232 / PR-228 / ADR-0062 — Stage 3 Phase γ Production module
  // (Work Orders v1). Operational area — the daily-driver shop-floor
  // workflow. S233 / PR-229 / ADR-0063 added the QA queue route
  // alongside Work orders; S234 / PR-230 / ADR-0064 adds Dispatch
  // (closes the Stage 3 → Stage 1 loop). All four sub-routes hang
  // off the same Production module; the operator's mental model is
  // "production workflow" not "four separate apps."
  {
    id: "production",
    area: "operational",
    label_hu: "Gyártás",
    label_en: "Production",
    glyph: "⚙",
    // S235 / PR-231 — Workshop is the wall-TV operator dashboard. It
    // sits at the TOP of the Production module so the shop-floor
    // station that parks on this URL lands on the at-a-glance view by
    // default; the operational sub-screens (Work orders / QA / Dispatch)
    // remain reachable below.
    routes: [
      { id: "workshop", label: "Műhely / Workshop" },
      { id: "work-orders", label: "Work orders" },
      // ADR-0129 P1b — CNC programs (FreeCAD drafts + release ceremony).
      { id: "cnc-programs", label: "CNC-programok / CNC programs" },
      { id: "qa", label: "QA queue" },
      { id: "dispatch", label: "Dispatch" },
    ],
  },
  // S424 / session-424 — audit-activity log. Operational area, after
  // Production. A daily-useful forensic surface ("what happened to quote
  // X / what did I do today", [[hulye-biztos]]) — the general,
  // cross-domain, filterable view of the whole tamper-evident ledger,
  // distinct from the per-invoice timeline in the invoice detail.
  {
    id: "audit",
    area: "operational",
    label_hu: "Napló",
    label_en: "Audit log",
    glyph: "⛓",
    routes: [{ id: "audit-events", label: "Tevékenységi napló / Activity log" }],
  },
  // S426 / ADR-0082 — DB snapshot + restore. Operational area, after the
  // audit log: a high-stakes recovery surface (the 2026-06-11 ART
  // corruption defence). List of validated logical snapshots + a
  // snapshot-now button + a guarded restore wizard.
  {
    id: "snapshots",
    area: "operational",
    label_hu: "Pillanatképek",
    label_en: "Snapshots",
    glyph: "🛟",
    routes: [{ id: "snapshots", label: "Adatbázis pillanatképek / DB snapshots" }],
  },
  // S429 — read-only closed-loop calibration. Operational area; per-family
  // coefficient + samples chart + recent skips. Computed, never tuned.
  {
    id: "calibration",
    area: "operational",
    label_hu: "Kalibráció",
    label_en: "Calibration",
    glyph: "🎯",
    routes: [{ id: "calibration", label: "Árazási kalibráció / Pricing calibration" }],
  },
  // S432 — material traceability. Operational area, after calibration. An
  // operator chain-of-custody lookup ("what touched this heat lot / this
  // material id" — quotes, work orders, invoices placeholder). No
  // dashboard tile (operational modules don't carry one).
  {
    id: "material-traceability",
    area: "operational",
    label_hu: "Anyagkövethetőség",
    label_en: "Material traceability",
    glyph: "🧬",
    routes: [
      {
        id: "material-traceability",
        label: "Anyagkövethetőség / Material traceability",
      },
    ],
  },
  // S439 — defense quality management (NCR + CAPA). Operational area, after
  // material traceability. Closes the quality loop: every marked part has a
  // traceable history of quality events. No dashboard tile (operational); the
  // dashboard surfaces an escalation banner instead.
  {
    id: "quality",
    area: "operational",
    label_hu: "Minőség",
    label_en: "Quality",
    glyph: "✅",
    routes: [
      { id: "quality-ncrs", label: "NCR-ek / NCRs" },
      // ADR-0199 — AS9102 FAIR + Certificate-of-Conformance reports.
      { id: "qc-reports", label: "QC-jelentések / QC reports" },
    ],
  },
  // S440 (ADR-0068) — procurement: purchase orders. Operational area, after
  // Quality. AVL-gated create + receiving (auto-NCR on failed inspection).
  {
    id: "purchasing",
    area: "operational",
    label_hu: "Beszerzés",
    label_en: "Purchasing",
    glyph: "🛒",
    routes: [{ id: "purchase-orders", label: "Megrendelések / POs" }],
  },
  // D-09 (S362) — DFARS 252.204-7012 cyber-incident reporting. Operational
  // area; the operator declares a detected cyber incident and the backend
  // fires `incident.cyber_detected`, computing the 72-hour DoD reporting
  // deadline when CDI or OCS is affected.
  {
    id: "compliance",
    area: "operational",
    label_hu: "Megfelelőség",
    label_en: "Compliance",
    glyph: "🛡️",
    routes: [
      { id: "cyber-incidents", label: "Kiberincidens / Cyber incident" },
      // D-15 — the 21 CFR Part 11 e-signature ceremony.
      { id: "e-signature", label: "E-aláírás / E-signature" },
    ],
  },
  {
    id: "master-data",
    area: "maintenance",
    label_hu: "Törzsadatok",
    label_en: "Master Data",
    glyph: "¶",
    routes: [
      { id: "partners", label: "Partners" },
      { id: "products", label: "Products" },
      // S427 — quoting-machine master data (name, family, envelope,
      // capacity). Lives beside partners + products in Master Data.
      { id: "machines", label: "Machines" },
      // S443 / ADR-0092 — QC inspection plans (feature × nominal × tol).
      { id: "inspection-plans", label: "Inspection plans" },
      // S428 — customer-type margin profiles.
      { id: "margin-profiles", label: "Margin profiles" },
      // S431 — Approved Vendor List (defense supplier approval).
      { id: "avl-vendors", label: "Approved vendors" },
    ],
  },
  {
    id: "settings",
    area: "maintenance",
    label_hu: "Beállítások",
    label_en: "Settings",
    glyph: "◌",
    routes: [
      { id: "tenant", label: "Tenant settings" },
      // S433 — multi-tenant admin (list / add / switch / archive /
      // restore). Sits beside the singular running-tenant identity
      // settings.
      { id: "tenants", label: "Tenants" },
      { id: "nav-credentials", label: "NAV credentials" },
      // S257 / PR-246 — MES adapter management (Settings → Adapters).
      // Maintenance-area route under Settings; operator-managed adapter
      // lifecycle (add / edit / delete) without env edits or restart.
      { id: "adapters", label: "Adapters" },
      // S266 / PR-255 — auto-quoting material catalogue (Settings →
      // Material catalogue). Operator-managed tunable table; the public
      // fields push to the storefront dropdown.
      { id: "material-catalogue", label: "Material catalogue" },
      // S180 / PR-180 — NAV-as-DR restore wizard. Maintenance-area
      // route under Settings (rare-touch, load-bearing-when-touched).
      { id: "restore-from-nav", label: "Restore from NAV" },
    ],
  },
  // S267 / PR-256 — auto-quoting engine tunables. A dedicated
  // maintenance-area module so the four quoting-engine tables read as
  // one sub-nav (complexity rules / tolerance multipliers / parameters
  // / stock adjustments) rather than being scattered across Settings.
  // The material catalogue (S266) deliberately stays under Settings
  // because its public projection is pushed to the storefront — it is
  // catalogue-and-storefront, NOT engine tuning.
  {
    id: "quoting",
    area: "maintenance",
    label_hu: "Árajánlat",
    label_en: "Quoting",
    glyph: "≈",
    routes: [
      { id: "quoting-complexity-rules", label: "Complexity rules" },
      { id: "quoting-tolerance-multipliers", label: "Tolerance multipliers" },
      { id: "quoting-parameters", label: "Global parameters" },
      { id: "quoting-stock-adjustments", label: "Stock adjustments" },
      // S4 / ADR-0094 Gap 2 — per-family machine EUR/min rate catalogue.
      { id: "quoting-machine-rates", label: "Machine rates" },
      // ADR-0112 Part C (D-19 C3) — Defense-only per-material drilling
      // cycle-time rate catalogue. Shown in both editions; a Portable build's
      // backend answers 403 and the screen shows a Defense-only notice.
      { id: "quoting-drilling-rates", label: "Drilling rates" },
      // S6 / ADR-0094 Gap 3 — per-process gear-generation coefficient catalogue.
      { id: "quoting-gear-processes", label: "Gear processes" },
      // T5 / ADR-0097 Part 2 — per-band tolerance cost-rate catalogue.
      { id: "quoting-tolerance-cost-rates", label: "Tolerance cost rates" },
      // S273 / PR-262 / ADR-0069 — material-side balances feed the DEAL
      // saga's `committed_qty +=` check. Read-only operator view in v1;
      // sits beside the engine tunables because the operator visits
      // both when prepping a new material grade for quoting.
      { id: "inventory-balances", label: "Inventory balances" },
    ],
  },
  // S281 / PR-266 — storefront email-relay queue inspector (ADR-0007).
  // Its own maintenance-area module so the operator has a stable place
  // to triage stuck mail. Read-only in v1; the daemon does retry +
  // termination on its own.
  {
    id: "email-relay",
    area: "maintenance",
    label_hu: "E-mail továbbító",
    label_en: "Email relay",
    glyph: "✉",
    routes: [{ id: "email-relay-queue", label: "Outbound queue" }],
  },
];

/** Look up the module that owns a given route. Total over `AppRoute`
 * by construction — the coverage pin enforces this. Returns the
 * matched `ErpModule` for in-chrome rendering of "this route's
 * parent module" and (transitively) the active area.
 *
 * Returns `null` ONLY if the registry has been edited inconsistently
 * (a route exists in `AppRoute` but no module claims it). The pin
 * catches that at build time, so callers in production code do not
 * need to handle the null path — but the type is honest about the
 * possibility rather than throwing, so a future hand-edited registry
 * bug surfaces as a missing-parent-header in chrome (visible) rather
 * than a runtime exception (silent crash). */
export function moduleForRoute(route: AppRoute): ErpModule | null {
  for (const m of MODULES) {
    for (const r of m.routes) {
      if (r.id === route) return m;
    }
  }
  return null;
}

/** Derive the active area for the route the operator is currently
 * on. The chrome uses this to (a) decide which area's modules to
 * render in the sidebar and (b) decide which area the topbar's
 * area-swap button targets.
 *
 * Resolution order:
 *   1. A module owns the route → that module's area.
 *   2. The route is an area-landing (`AREA_LANDING_ROUTES`) →
 *      that landing's area (PR-79 — the maintenance dashboard's
 *      home route).
 *   3. Defence-in-depth fallback "operational" for unknown routes
 *      (`parseRoute` already routes unknowns to the default
 *      `invoices` route, so this branch is rarely hit). */
export function areaForRoute(route: AppRoute): ErpArea {
  const owner = moduleForRoute(route);
  if (owner !== null) return owner.area;
  for (const [area, landing] of Object.entries(AREA_LANDING_ROUTES) as [
    ErpArea,
    AppRoute,
  ][]) {
    if (landing === route) return area;
  }
  return "operational";
}

/** Return every module belonging to a given area, preserving the
 * registry's declared order. Used by the sidebar to render the
 * active area's contents only. */
export function modulesInArea(area: ErpArea): ErpModule[] {
  return MODULES.filter((m) => m.area === area);
}

/** PR-79 / session 102 — per-area landing route. The chrome's
 * area-swap (topbar gear) navigates to the landing for the target
 * area; the landing is the area's "home". Today:
 *
 *   - operational → no landing route; the area's daily-driver
 *     screen (Invoices) IS the home, so the entry point falls
 *     through to the first module's first route.
 *   - maintenance → "maintenance" — a tile-grid dashboard that
 *     glances at each maintenance module + live status counts
 *     (partner count, bank-account count, NAV cred presence).
 *     PR-79 ships this dashboard.
 *
 * The closed-vocab `AREA_LANDING_ROUTES` table is the single source
 * of truth: the route-coverage pin in `erp-modules.test.ts` exempts
 * these from per-module ownership (they are AREA affordances, not
 * MODULE routes), and `defaultRouteForArea` consults this table
 * first before falling through to the first-module-first-route
 * default. Adding a future operational dashboard is a one-line
 * widening here. */
export const AREA_LANDING_ROUTES: Partial<Record<ErpArea, AppRoute>> = {
  maintenance: "maintenance",
};

/** PR-78 / PR-79 — the route the chrome's area-swap (topbar gear)
 * navigates to when entering an area. PR-79 elevates the maintenance
 * area to its own landing dashboard route (`#/maintenance`); the
 * operational area keeps the pre-existing fall-through to the first
 * module's first VISIBLE route (`#/invoices`) because that is the
 * area's actual daily-driver home, not a dashboard.
 *
 * PR-87 / session-112 — skip routes marked `hidden: true` (e.g. the
 * full-page `invoices-new` issuance form) so the topbar's "back to
 * operational" button never lands the operator on an action sub-page
 * by accident. A module with ONLY hidden routes effectively has no
 * area entry; in practice every module ships at least one visible
 * row, so this is defence-in-depth.
 *
 * Returns `null` only for an empty area with no landing — a registry
 * inconsistency the pin would catch. */
export function defaultRouteForArea(area: ErpArea): AppRoute | null {
  const landing = AREA_LANDING_ROUTES[area];
  if (landing !== undefined) return landing;
  const modules = modulesInArea(area);
  if (modules.length === 0) return null;
  const firstVisible = modules[0].routes.find((r) => r.hidden !== true);
  return firstVisible?.id ?? null;
}

// ── PR-79 / session 102 — maintenance dashboard tile config ────────────
//
// The maintenance landing dashboard (`#/maintenance`) renders a tile
// grid: one tile per *route* in the maintenance area. Each tile shows
// a bilingual label + description plus a live "status" — a small
// glance metric fetched from an existing read-only backend route. The
// statusKind is a closed-vocab discriminator the dashboard component
// dispatches on; adding a new status-kind is a deliberate one-line
// widening here + a render arm in the component (CLAUDE.md rule 7,
// surface conflicts don't average them).
//
// Pinned by `erp-modules.test.ts`:
//   - tile shape (non-empty fields, bilingual labels + descriptions),
//   - one tile per non-landing maintenance route,
//   - every tile's moduleId resolves to a maintenance-area module,
//   - every tile's route is a maintenance-area route owned by its
//     declared moduleId,
//   - the statusKind set matches the closed vocab.

/** Closed-vocab status discriminator on a maintenance tile. The
 * dashboard component dispatches on this to pick the read endpoint +
 * the chip's render. Adding a status kind is an explicit widening
 * (deny-default) — there is no "Other" or "Unknown" bucket. */
export type MaintenanceTileStatusKind =
  | "PartnerCount"
  | "ProductCount"
  // S427 — count of active (non-archived) quoting machines.
  | "MachineCount"
  // S443 / ADR-0092 — count of active (non-archived) QC inspection plans.
  | "InspectionPlanCount"
  // S428 — count of active (non-archived) margin profiles.
  | "MarginProfileCount"
  // S431 — count of AVL vendors.
  | "AvlVendorCount"
  | "BankAccountCount"
  | "NavCredStatus"
  // S180 / PR-180 — count of already-restored invoices in the
  // `restored_invoice` mirror table. The tile's chip surfaces "N
  // restored rows" so the operator can see at a glance whether
  // disaster recovery has been used.
  | "RestoredInvoiceCount"
  // S257 / PR-246 — count of registered MES adapters. The tile's chip
  // surfaces "N adapters" so the operator sees at a glance how many
  // are configured.
  | "AdapterCount"
  // S266 / PR-255 — count of material grades in the auto-quoting
  // catalogue. The tile's chip surfaces "N materials".
  | "MaterialCount"
  // S267 / PR-256 — auto-quoting tunables: complexity-rule count,
  // tolerance-multiplier count (fixed 5 in v1), parameters "ok / not
  // tuned" status, stock-adjustment row count.
  | "ComplexityRuleCount"
  | "ToleranceMultiplierCount"
  | "ParametersStatus"
  | "StockAdjustmentCount"
  // S4 / ADR-0094 Gap 2 — count of per-family machine-rate rows.
  | "MachineRateCount"
  // ADR-0112 Part C (D-19 C3) — count of per-material drilling-rate rows
  // (Defense-only; the chip reads "Defense-only" on a Portable build, where
  // the backend answers 403).
  | "DrillingRateCount"
  | "GearProcessCount"
  // T5 / ADR-0097 Part 2 — count of per-band tolerance cost-rate rows
  // (seeded zero-contribution, 5 bands, on a fresh tenant).
  | "ToleranceCostRateCount"
  // S273 / PR-262 / ADR-0069 — material-side inventory balances. The
  // tile's chip surfaces "N grades" — the count of `(tenant,
  // material_grade)` rows the operator has seeded balances for. Zero
  // is the most common state for a fresh tenant; the first DEAL auto-
  // upserts a row, after which the operator visits to set
  // `on_hand_qty`.
  | "InventoryBalanceCount"
  // S281 / PR-266 — count of `outbound_email_queue` rows (all
  // states). Surfaced as "N queued / sent / failed" in the chip; zero
  // is the most common state when no storefront relay traffic has
  // flowed.
  | "EmailRelayQueueCount"
  // S433 — count of registered tenants (Active + Demo + Archived). The
  // tile's chip surfaces "N tenants".
  | "TenantCount";

/** One tile on the maintenance landing dashboard. The dashboard
 * renders the tiles grouped under their sub-area headers (today:
 * MASTER DATA, SETTINGS) — i.e. by the resolved module's id. The
 * tile knows nothing about fetching; the dashboard component owns
 * the read calls (failure-isolated per tile per the PR-74/PR-75
 * loadError + retry pattern). */
export interface MaintenanceTile {
  moduleId: ErpModuleId;
  route: AppRoute;
  label_hu: string;
  label_en: string;
  description_hu: string;
  description_en: string;
  statusKind: MaintenanceTileStatusKind;
}

/** The maintenance landing's tile registry. Display order is the
 * order here. One tile per non-landing maintenance route — adding a
 * new maintenance route without a tile fails the coverage pin in
 * `erp-modules.test.ts`, surfacing as a build error rather than a
 * silently missing tile on the dashboard. */
export const MAINTENANCE_TILES: MaintenanceTile[] = [
  {
    moduleId: "master-data",
    route: "partners",
    label_hu: "Partnerek",
    label_en: "Partners",
    description_hu: "Ügyfelek és beszállítók kezelése",
    description_en: "Manage customers & vendors",
    statusKind: "PartnerCount",
  },
  {
    moduleId: "master-data",
    route: "products",
    label_hu: "Termékek",
    label_en: "Products",
    description_hu: "Katalógus: név, mértékegység, ár",
    description_en: "Catalog: name, unit of measure, price",
    statusKind: "ProductCount",
  },
  // S427 — quoting-machine master data tile.
  {
    moduleId: "master-data",
    route: "machines",
    label_hu: "Gépek",
    label_en: "Machines",
    description_hu: "Géppark: család, befoglaló méret, kapacitás",
    description_en: "Machine park: family, envelope, capacity",
    statusKind: "MachineCount",
  },
  // S443 / ADR-0092 — QC inspection plans tile.
  {
    moduleId: "master-data",
    route: "inspection-plans",
    label_hu: "Ellenőrzési tervek",
    label_en: "Inspection plans",
    description_hu: "Jellemző × névleges × tűrés ellenőrzési tervek",
    description_en: "Feature × nominal × tolerance inspection plans",
    statusKind: "InspectionPlanCount",
  },
  // S428 — customer-type margin profiles tile.
  {
    moduleId: "master-data",
    route: "margin-profiles",
    label_hu: "Árrés profilok",
    label_en: "Margin profiles",
    description_hu: "Vevőtípusonkénti cél- és minimum árrés",
    description_en: "Target + floor margin per customer type",
    statusKind: "MarginProfileCount",
  },
  // S431 — Approved Vendor List tile.
  {
    moduleId: "master-data",
    route: "avl-vendors",
    label_hu: "Jóváhagyott beszállítók",
    label_en: "Approved vendors",
    description_hu: "Beszállítói jóváhagyás, kategória, szűrés, PO-zár",
    description_en: "Vendor approval, categories, screening, PO gate",
    statusKind: "AvlVendorCount",
  },
  {
    moduleId: "settings",
    route: "tenant",
    label_hu: "Cégadatok",
    label_en: "Tenant Settings",
    description_hu: "Azonosság, bankszámlák, megjelenés",
    description_en: "Identity, bank accounts, branding",
    statusKind: "BankAccountCount",
  },
  {
    // S433 — multi-tenant admin (list / add / switch / archive / restore).
    moduleId: "settings",
    route: "tenants",
    label_hu: "Bérlők",
    label_en: "Tenants",
    description_hu: "Bérlők kezelése és váltás",
    description_en: "Manage tenants & switch",
    statusKind: "TenantCount",
  },
  {
    moduleId: "settings",
    route: "nav-credentials",
    label_hu: "NAV hitelesítés",
    label_en: "NAV Credentials",
    description_hu: "Technikai felhasználó és kulcsok",
    description_en: "Technical user & keys",
    statusKind: "NavCredStatus",
  },
  // S257 / PR-246 — MES adapter management tile. One-click adapter
  // lifecycle so the operator never edits env + restarts.
  {
    moduleId: "settings",
    route: "adapters",
    label_hu: "Adapterek",
    label_en: "Adapters",
    description_hu: "Gyártási adapterek kezelése",
    description_en: "Manage manufacturing adapters",
    statusKind: "AdapterCount",
  },
  // S266 / PR-255 — auto-quoting material catalogue tile. Operator-
  // managed tunable table; the public fields push to the storefront.
  {
    moduleId: "settings",
    route: "material-catalogue",
    label_hu: "Anyagkatalógus",
    label_en: "Material catalogue",
    description_hu: "Árazási anyagtábla, webáruház-feltöltéssel",
    description_en: "Pricing material table, pushed to the storefront",
    statusKind: "MaterialCount",
  },
  // S180 / PR-180 — NAV-as-DR restore wizard tile. Operator-touch
  // surface for "the local DuckDB is gone — pull our year-of-record
  // from NAV." Rare-touch, load-bearing-when-touched.
  {
    moduleId: "settings",
    route: "restore-from-nav",
    label_hu: "Visszaállítás NAV-ból",
    label_en: "Restore from NAV",
    description_hu: "Vészhelyzeti adat-visszaállítás",
    description_en: "Disaster recovery — restore invoice data",
    statusKind: "RestoredInvoiceCount",
  },
  // S267 / PR-256 — four tiles for the new Quoting module. They each
  // have a tiny status chip (count or "configured") and click through
  // to the operator-tunable form. The four sit side-by-side so the
  // operator's mental model is "tune the engine" as one sub-area.
  {
    moduleId: "quoting",
    route: "quoting-complexity-rules",
    label_hu: "Komplexitás",
    label_en: "Complexity rules",
    description_hu: "Jellemző × méret × darab szabályok",
    description_en: "Feature × size × count rules",
    statusKind: "ComplexityRuleCount",
  },
  {
    moduleId: "quoting",
    route: "quoting-tolerance-multipliers",
    label_hu: "Tűrés-szorzók",
    label_en: "Tolerance multipliers",
    description_hu: "Tűréstartomány szerinti gépidő-szorzó",
    description_en: "Per-band machining-time multiplier",
    statusKind: "ToleranceMultiplierCount",
  },
  {
    moduleId: "quoting",
    route: "quoting-parameters",
    label_hu: "Globális paraméterek",
    label_en: "Global parameters",
    description_hu: "Selejt, fedezet, általános költség",
    description_en: "Scrap, margin, overhead",
    statusKind: "ParametersStatus",
  },
  {
    moduleId: "quoting",
    route: "quoting-stock-adjustments",
    label_hu: "Készlet-korrekciók",
    label_en: "Stock adjustments",
    description_hu: "Anyag × készletállapot árszorzó",
    description_en: "Material × stock-status price tweak",
    statusKind: "StockAdjustmentCount",
  },
  // S4 / ADR-0094 Gap 2 — per-family machine EUR/min rate tile.
  {
    moduleId: "quoting",
    route: "quoting-machine-rates",
    label_hu: "Gépdíjak",
    label_en: "Machine rates",
    description_hu: "Gépcsaládonkénti EUR/perc + lights-out",
    description_en: "Per-family EUR/min + lights-out factor",
    statusKind: "MachineRateCount",
  },
  // ADR-0112 Part C (D-19 C3) — per-material drilling cycle-time rate tile.
  // Defense-only: the chip reads "Defense-only" on a Portable build.
  {
    moduleId: "quoting",
    route: "quoting-drilling-rates",
    label_hu: "Fúrási díjak",
    label_en: "Drilling rates",
    description_hu: "Anyagcsoportonkénti fúrási ciklusidő-együtthatók (védelmi)",
    description_en: "Per-material drilling cycle-time coefficients (Defense-only)",
    statusKind: "DrillingRateCount",
  },
  // S6 / ADR-0094 Gap 3 — per-process gear-generation coefficient tile.
  {
    moduleId: "quoting",
    route: "quoting-gear-processes",
    label_hu: "Fogazási eljárások",
    label_en: "Gear processes",
    description_hu: "Eljárásonkénti fog-generálási idő-együtthatók",
    description_en: "Per-process tooth-generation time coefficients",
    statusKind: "GearProcessCount",
  },
  // T5 / ADR-0097 Part 2 — per-band tolerance cost-rate catalogue tile.
  {
    moduleId: "quoting",
    route: "quoting-tolerance-cost-rates",
    label_hu: "Tűrési költségek",
    label_en: "Tolerance cost rates",
    description_hu: "Sávonkénti tűrés-költségtényezők (mérés, CMM, selejt, csiszolás)",
    description_en: "Per-band tolerance cost drivers (gauging, CMM, scrap, grinding)",
    statusKind: "ToleranceCostRateCount",
  },
  // S273 / PR-262 / ADR-0069 — material-side balances tile. Read-only
  // operator surface that surfaces the DEAL saga's `committed_qty`
  // ledger; sits beside the four engine tunables so the operator's
  // mental model is "tune the engine + see the material side as one
  // sub-area."
  {
    moduleId: "quoting",
    route: "inventory-balances",
    label_hu: "Anyagkészlet",
    label_en: "Inventory balances",
    description_hu: "On-hand / reserved / committed anyagminőség szerint",
    description_en: "On-hand / reserved / committed per material grade",
    statusKind: "InventoryBalanceCount",
  },
  // S281 / PR-266 — storefront email-relay queue tile (ADR-0007). The
  // operator visits when triaging stuck outbound mail; the daemon
  // does retry + termination autonomously, but this tile is the
  // forensic surface.
  {
    moduleId: "email-relay",
    route: "email-relay-queue",
    label_hu: "Kimenő levélsor",
    label_en: "Outbound queue",
    description_hu: "Storefront továbbított levelek állapota",
    description_en: "Storefront-relayed mail status",
    statusKind: "EmailRelayQueueCount",
  },
];
