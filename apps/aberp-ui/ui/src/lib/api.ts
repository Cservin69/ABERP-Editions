// Tauri command surface — the SPA's ONLY path to the backend.
//
// Per ADR-0021 §Part B, the wire protocol is HTTPS+JSON. The TLS
// termination + bearer-token attachment + fingerprint pinning all
// happen in Rust (see `apps/aberp-ui/src/commands.rs`). The SPA
// never sees the URL, the cert, or the token.
//
// Per ADR-0007 §"Tauri allow-list", the SPA is treated as
// semi-trusted. Every command here has a matching `#[tauri::command]`
// handler on the Rust side; the names MUST stay in sync. The Rust
// `tauri::generate_handler!` macro lists the four names in
// `lib.rs`'s `Builder::default()` chain.

import { invoke } from "@tauri-apps/api/core";

import { isDemoMode } from "./workshop-demo-mode";
import { getMockDashboard } from "./workshop-mock-data";
// S424 — the audit-events list row shape is owned by the pure helper
// module (it's what the sort/filter helpers operate on); api.ts reuses
// it for the wire response type so the row is defined once.
import type { AuditEventRow } from "./audit-events-list";
// S426 — the snapshot row shape is owned by the pure helper module; api.ts
// reuses it for the wire response type so the row is defined once.
import type { SnapshotItem } from "./snapshots-list";
import type { CalibrationOverview } from "./calibration";

/** PR-44ε / session-53 — typed wire mirror for the `aberp_billing::Currency`
 * enum per ADR-0037 §3. Two variants today (HUF + EUR); third-currency
 * widening is named-deferred per ADR-0037 §5 (operator-signs-a-customer
 * trigger). Wire form is the `rename_all = "UPPERCASE"` ISO 4217 string
 * — matches `Currency::iso_code()` on the Rust side. Pinned by
 * `invoice_list_item_emits_currency` +
 * `invoice_detail_emits_currency_and_rate_metadata` on the Rust side;
 * TS reads the wire shape strictly via this typed union so a backend
 * drift surfaces at `npm run check`. */
export type Currency = "HUF" | "EUR";

/** PR-73 / ADR-0040 §addendum — denormalized per-invoice bank-account
 * snapshot mirror of `serve::BankAccountSnapshotResponse`. Carried on
 * BOTH the list-row and the detail wire shape so a single TS interface
 * drives both surfaces. `null` for pre-PR-73 / CLI-issued invoices
 * (which have NULL across the five `bank_account_*` DuckDB columns).
 * The `InvoiceDetail.svelte` "Pay to" sub-section renders the snapshot;
 * the list view does not. */
export interface BankAccountSnapshot {
  /** `bnk_<26-char>` deterministic id from the seller-banks schema. */
  id: string;
  /** ISO 4217 string matching the invoice's currency. */
  currency: Currency;
  /** Account number string verbatim (IBAN form for EUR, domestic for HUF). */
  account_number: string;
  /** Operator-typed bank name (e.g., `"Erste Bank"`). */
  bank_name: string;
  /** SWIFT/BIC code (8 or 11 chars). */
  swift_bic: string;
}

/** Single invoice row — shape mirrors `serve::InvoiceListItem`. */
export interface InvoiceListItem {
  invoice_id: string;
  sequence_number: number;
  fiscal_year: number;
  state: InvoiceState;
  /** Units depend on `currency` per PR-44ε / session-53: for
   * `currency === "HUF"` this is whole forints (HUF has no sub-unit;
   * the `Huf` newtype stores it as `i64`). For `currency === "EUR"`
   * this is EUR cents (the issuance-path posture per PR-44γ stores
   * EUR amounts in the underlying `i64` as cents and re-uses the
   * `Huf` wrapper at the per-line layer until PR-44δ+1 lifts
   * `LineItem` to a typed-EUR shape). `null` while billing still has
   * the invoice as a draft (no totals persisted yet); the backend
   * serialises this as `null` from `Option<i64>`. The list-row
   * formatter in `format.ts` reads `currency` to pick HUF-vs-EUR
   * display. */
  total_gross: number | null;
  /** PR-31 / session-35 — chain-link affordance for list rows
   * (session-30-named Option M). `true` iff this invoice is the
   * base of at least one InvoiceStornoIssued or
   * InvoiceModificationIssued chain entry. The list-row renderer
   * surfaces a small `↘` badge next to the state chip when this
   * is true; the badge is non-interactive (the row click already
   * opens the detail modal). Pinned by
   * `list_invoices_emits_has_chain_children` on the Rust side; TS
   * reads the wire shape strictly via this typed field so a
   * backend drift surfaces at `npm run check`. */
  has_chain_children: boolean;
  /** ADR-0049 §Screen render (session 156) — `true` iff this row IS a
   * storno (the chain child). The backend stores the storno's
   * `total_gross` positive (negation lives only in the NAV-XML / PDF
   * path); the list-row total formatter negates the displayed value
   * when this is true so the screen matches the buyer-facing PDF
   * (`-127 000 Ft`). Derived from the ledger, NOT a DB column. Pinned
   * by `invoice-list-storno-negation.test.ts`. */
  is_storno: boolean;
  /** PR-44ε / session-53 — currency on the list-row wire shape per
   * ADR-0037 §1.a + §3. The list-row formatter consumes this
   * field to pick the HUF-vs-EUR symbol + minor-unit interpretation
   * for `total_gross`; without it, an EUR invoice's cents would
   * render as forints (off by a factor of 100 + wrong symbol).
   * Pinned by `invoice_list_item_emits_currency` on the Rust side. */
  currency: Currency;
  /** PR-65 / session-86 — buyer label for the SPA's list-row Partner
   * column (Tier-1 UX lift). Best-effort read of the PR-47α / A174
   * side-stored `<ULID>.input.json`'s `customer.name` field on the
   * Rust side; `null` for CLI-issued invoices, pre-PR-47α SPA-issued
   * invoices, or any I/O failure. The SPA renders the value via
   * `buyerColumnDisplay` in `./invoice-list.ts`, which falls back to
   * a quiet em-dash placeholder on `null` rather than fabricating a
   * label. Pinned by `invoice_list_item_emits_buyer_name` on the
   * Rust side; TS reads the wire shape strictly via this typed
   * field so a backend drift surfaces at `npm run check`. */
  buyer_name: string | null;
  /** PR-70 / ADR-0039 §2 — operational payment-receipt summary for
   * the SPA's "Paid" chip + quick-action gating. `null` for unpaid
   * invoices; the SPA renders no Paid badge + shows the "💰 Pay"
   * quick action on the row when the state is `Finalized`. Pinned
   * by `invoice_list_item_emits_payment` on the Rust side (PR-70
   * pin set); TS reads the wire shape strictly via this typed field
   * so a backend drift surfaces at `npm run check`. */
  payment: PaymentRecordSummary | null;
  /** PR-73 / ADR-0040 §addendum — denormalized bank-account snapshot.
   * `null` for pre-PR-73 / CLI-issued invoices. The list view does
   * not render this field today; it rides on the same wire shape as
   * `InvoiceDetail.bank_account` so a single TS interface drives both. */
  bank_account: BankAccountSnapshot | null;
  /** PR-213 / S215 — closed-vocab row discriminator for the unified
   * invoices list per ADR-0058. `"Own"` rows come from the canonical
   * `invoice` table (full audit-ledger lifecycle, every write-back
   * affordance applies); `"ExtNav"` rows come from the
   * `restored_invoice` NAV-mirror table (S180 — invoices NAV says
   * were issued under our `supplierTaxNumber` but that we did NOT
   * issue through ABERP, e.g. Billingo or manual). The SPA reads
   * this strictly to (a) render the Kind column and (b) hide every
   * write-back action (Submit / Storno / Pay) on ExtNav rows — they
   * are read-only by construction (we observe them; we do not own
   * them). Pinned by `invoice_list_item_emits_row_kind` on the
   * Rust side. */
  row_kind: RowKind;
  /** PR-213 / S215 — raw NAV-emitted `<invoiceNumber>` for ExtNav
   * rows; `null` for Own rows. The SPA surfaces this on the ExtNav
   * row as the operator-readable identity (the digest does not
   * carry a buyer name AND the `sequence_number` slot is meaningless
   * for non-ABERP invoices). For Own rows the operator already has
   * the composed `${fiscal_year}-${sequence_number}` identifier;
   * this field stays `null` there. */
  source_nav_invoice_number: string | null;
  /** S242 / PR-236 — canonical ISO-8601 `YYYY-MM-DD` issue date
   * (Hungarian `Kelt` / "Issued"), surfaced on the Outgoing tab's
   * "Issued" column. `null` ONLY for Draft rows (S236 — pre-issuance
   * `invoice_draft` entries that have no issue date by construction);
   * Own non-drafts and ExtNav rows always carry a date. The SPA's
   * column renderer treats `null` as an empty cell, NOT an em-dash
   * placeholder, per the PR-236 brief. Pinned by
   * `invoice_list_item_emits_issue_date` on the Rust side. */
  issue_date: string | null;
  /** S262 / PR-251 — canonical ISO-8601 `YYYY-MM-DD` payment deadline
   * (Hungarian `Fizetési határidő`). The AR-aging anchor consumed by the
   * Finance dashboard's receivables-aging bucket click-through (the
   * outgoing list filters rows into the same buckets the backend
   * `reports::aging_bucket_for` computes). Resolved value (billing read
   * path falls NULL → issue_date per PR-84), so `Own` non-draft rows
   * always carry a date; `null` for `Draft` (pre-issuance) and `ExtNav`
   * (digest mirror has no deadline). Pinned by
   * `invoice_list_item_emits_payment_deadline` on the Rust side. */
  payment_deadline: string | null;
}

/** PR-213 / S215 — closed-vocab row discriminator for the unified
 * invoices list per ADR-0058. Wire form is the PascalCase string
 * the Rust `RowKind` serialises to. */
export type RowKind = "Own" | "ExtNav";

/** Possible derived states from `InvoiceTrace::derive_state` on the
 * backend. Kept in lockstep with that `&'static str` ladder per
 * ADR-0036 §2 — eleven labels, lifecycle-ordered. A state the
 * backend invents without a matching union member here renders as
 * the raw string but does not break the table; the `labelMeta`
 * helper in `./labels.ts` falls back to a muted "?" pill so the
 * silent miss is visible per CLAUDE.md rule 12. */
export type InvoiceState =
  // S236 / PR-230b — pre-allocation Draft state for `invoice_draft`
  // rows. Surfaced by the unified list when `RowKind::Own` rows come
  // from the new third source. Renders with the Draft chip from
  // labels.ts; NAV submit + PDF affordances disabled.
  | "Draft"
  | "Unknown"
  | "Ready"
  | "Pending"
  | "PendingNavExists"
  | "Submitted"
  | "Recovered"
  | "Finalized"
  | "Rejected"
  | "Storno"
  | "Amended"
  | "Abandoned"
  // S434 — issued under a NAV-disabled tenant: PDF + audit trail, but
  // never submitted to NAV. Renders the "LOCAL ONLY (no NAV)" badge.
  | "LocalOnly";

/** One audit-ledger entry — shape mirrors `serve::AuditEntryView`. */
export interface AuditEntryView {
  seq: number;
  kind: string;
  actor: string;
  occurred_at: string;
  /** PR-26 / session-30 — chain-link affordance for the detail
   * modal. Non-null for `InvoiceStornoIssued` /
   * `InvoiceModificationIssued` entries (the typed payload's
   * `base_invoice_id` field per ADR-0023 / ADR-0024); `null` for
   * every other kind. `InvoiceDetail.svelte` renders the field as
   * a clickable navigation to the base invoice when present.
   * Pinned by `audit_view_of_emits_chain_base_invoice_id` on the
   * Rust side; TS reads the wire shape strictly via this typed
   * field so a backend drift surfaces at `npm run check`. */
  chain_base_invoice_id: string | null;
  /** PR-27 / session-31 — full typed payload as raw JSON
   * (whatever `audit_payloads::*` serialised). Rendered by
   * `InvoiceDetail.svelte` under a per-row expansion toggle as
   * pretty-printed JSON; the operator inspects every typed payload
   * field (chain digests, idempotency keys, NAV-emitted
   * timestamps, ack-status strings) without dumping the whole
   * bundle. `unknown` keeps the TS type honest — the shape varies
   * per `EventKind` and the renderer treats it as opaque JSON. A
   * malformed payload (which would indicate direct DB tampering)
   * serialises as `null` from the backend; the renderer prints
   * `null` rather than crashing the view. Pinned by
   * `audit_view_of_emits_typed_payload` on the Rust side. */
  payload: unknown;
}

/** PR-32 / session-36 — chain-children list entry. One per storno
 * / modification invoice issued against a base. The detail-modal
 * renderer lists these in a section between the meta-grid and the
 * audit-trail table; each `invoice_id` is a clickable affordance
 * that reuses the same `onNavigate` callback as the audit-row
 * chain-link button (PR-26). Pinned by
 * `invoice_detail_emits_chain_children` on the Rust side. */
export interface ChainChildView {
  kind: ChainChildKind;
  invoice_id: string;
  /** PR-41 / session-45 — per-base chain index allocated at issuance
   * time (`InvoiceStornoIssuedPayload.modification_index` /
   * `InvoiceModificationIssuedPayload.modification_index` on the
   * Rust side). Shared name space across both kinds: the next
   * storno or modification against the same base receives
   * `max(modification_index) + 1` per
   * `next_modification_index_in_tx` in `issue_storno.rs` /
   * `issue_modification.rs`. Operator-meaningful as the per-row
   * answer to "which entry in this base's chain?"; the
   * detail-modal renderer surfaces it as a leading `#N` glyph on
   * each chain-children row. Pinned by
   * `invoice_detail_emits_chain_children` on the Rust side; TS
   * reads the wire shape strictly via this typed field so a
   * backend drift surfaces at `npm run check`. */
  modification_index: number;
  /** S369 / S370 — the chain CHILD's own derived lifecycle state.
   * Before S369 the chain-children list rendered only the kind chip,
   * so a NAV-rejected storno (the `INVOICE_LINE_ALREADY_EXISTS`
   * failure this fix addresses) was invisible on the base's detail
   * view. The renderer now mounts a state chip per child row using
   * the same `labelMeta` dispatch as the meta-grid state chip. Pinned
   * by `invoice_detail_chain_children_carry_child_state` on the Rust
   * side. */
  state: InvoiceState;
  /** S369 / S370 — the chain child's latest NAV ack, same typed wire
   * form as `InvoiceDetail.last_ack_status`. `"ABORTED"` is the value
   * that surfaces a NAV-rejected storno; `null` when the child has no
   * ack yet. The renderer shows it as an ack chip alongside the kind
   * + state chips. */
  last_ack_status: AckStatus | null;
}

/** PR-32 / session-36 — typed kind discriminator for chain-children
 * rows. PascalCase wire mirror of the two terminal `InvoiceState`
 * labels (`Storno` / `Amended`); the SPA's `labels.ts` carries the
 * same labels at the state-chip layer, so a chain-children row
 * renders with the same affordance the operator already
 * recognises from the list-row chip.
 *
 * PR-37 / session-41 — tightened via `Extract<InvoiceState, ...>` so
 * the PR-34 `labelMeta(kind)` dispatch's `ChainChildKind ⊆ InvoiceState`
 * invariant is pinned at the type level. If a future ADR drops or
 * renames one of the two terminal labels in `InvoiceState`, this
 * alias degenerates (to `"Amended"`, `"Storno"`, or `never`) and
 * every consumer fails `npm run check` per CLAUDE.md rule 12 (fail
 * loud) rather than silently dispatching to the muted "?" fallback.
 * The runtime shape is byte-identical pre/post PR-37 — the Extract
 * evaluates to the same `"Storno" | "Amended"` union today; only the
 * type-level dependency on `InvoiceState` is new. */
export type ChainChildKind = Extract<InvoiceState, "Storno" | "Amended">;

/** PR-33 / session-37 — typed wire mirror for the four NAV v3.0
 * `processingResult` values (Option Q). Mirrors `serve::AckStatus`
 * under serde's `rename_all = "UPPERCASE"` so the wire form is the
 * verbatim NAV literal. Two intermediate values
 * (`RECEIVED`, `PROCESSING`) and two terminal (`SAVED`, `ABORTED`)
 * per ADR-0009 §2; the deprecated pre-v3.0 `DONE` value is NOT
 * represented — the NAV-transport inbound parser rejects it and the
 * audit-ledger never persists it. Pinned by
 * `ack_status_wire_shape_pins_uppercase_strings` on the Rust side;
 * TS reads the wire shape strictly via the
 * `last_ack_status: AckStatus | null` field on `InvoiceDetail` so a
 * backend drift surfaces at `npm run check`. */
export type AckStatus = "RECEIVED" | "PROCESSING" | "SAVED" | "ABORTED";

/** PR-70 / ADR-0039 §2 — typed wire mirror of the four closed-vocab
 * payment methods on `serve::PaymentMethod` (Rust enum). PascalCase
 * variant identifiers verbatim per CLAUDE.md rule 7 (closed-vocab).
 * Drift between this union and the Rust enum surfaces at three layers:
 * the Rust-side `payment_method_wire_shape_pins_pascalcase_strings`
 * test pins each variant's JSON form; the SPA's
 * `paymentMethodLabel` dispatch covers every variant via TypeScript's
 * exhaustive-match check; the route's `deserialize` fails loud on
 * unrecognised wire strings. */
export type PaymentMethod = "BankTransfer" | "Cash" | "Card" | "Other";

/** PR-70 / ADR-0039 §2 — typed wire mirror of the operational payment
 * record carried on `InvoiceListItem.payment` /
 * `InvoiceDetail.payment`. Mirrors `serve::PaymentRecordSummary` on
 * the Rust side; pinned to PaymentRecord drift via the Rust-side
 * round-trip tests in `audit_payloads.rs`. */
export interface PaymentRecordSummary {
  /** Operator-supplied payment date in canonical YYYY-MM-DD form. */
  paid_at: string;
  /** Amount paid in the invoice's stored minor-unit form (whole
   * forints for HUF, EUR cents for EUR). Mirrors the
   * `InvoiceListItem.total_gross` shape — divide by 100 on the EUR
   * branch for display. */
  amount_minor: number;
  /** ISO-4217 currency code matching the invoice's currency. */
  currency: string;
  /** Closed-vocab payment method per [`PaymentMethod`]. */
  method: PaymentMethod;
  /** Optional free-form operator note (bank transaction id, cheque
   * number, etc.). `null` when the operator left the field blank. */
  reference: string | null;
}

/** The single-invoice detail — shape mirrors
 * `serve::InvoiceDetailResponse`. */
export interface InvoiceDetail {
  invoice_id: string;
  sequence_number: number;
  fiscal_year: number;
  state: InvoiceState;
  total_gross: number | null;
  /** ADR-0049 §Screen render (session 156) — `true` iff this invoice IS
   * a storno (the chain child). The detail modal negates the displayed
   * total when true, matching the buyer-facing PDF. Mirrors
   * `InvoiceListItem.is_storno`; derived from the ledger, NOT a DB
   * column. */
  is_storno: boolean;
  audit_entries: AuditEntryView[];
  /** PR-32 / session-36 — chain-children list (Option T). For an
   * invoice that is the BASE of at least one chain entry, this
   * array enumerates every storno / modification invoice issued
   * against it, in ledger-walk (i.e., issuance) order. Empty for
   * invoices with no chain children (NOT null — the backend
   * always emits a JSON array). The detail-modal renderer
   * conditionally renders the section only when the array is
   * non-empty. Pinned by `invoice_detail_emits_chain_children` on
   * the Rust side; TS reads the wire shape strictly so a backend
   * drift surfaces at `npm run check`. */
  chain_children: ChainChildView[];
  /** PR-33 / session-37 — latest NAV ack for this invoice (Option Q).
   * `null` when no `InvoiceAckStatus` audit entry has been written
   * yet (Draft / Pending lifecycle states) OR when a persisted
   * string fails to parse as one of the four NAV v3.0 values (the
   * audit-entries drill-down still surfaces the raw string via
   * `payload`, so no information is lost). The detail-modal
   * renderer surfaces the value as a meta-grid row next to State /
   * Total (gross). Pinned by `invoice_detail_emits_last_ack_status`
   * on the Rust side; TS reads the wire shape strictly via this
   * typed field so a backend drift surfaces at `npm run check`. */
  last_ack_status: AckStatus | null;
  /** PR-44ε / session-53 — currency on the detail wire shape per
   * ADR-0037 §1.a + §3. Same union as `InvoiceListItem.currency`.
   * The detail-modal renderer reads this field to pick the
   * HUF-vs-EUR `total_gross` formatter AND to gate the conditional
   * render of the four rate-metadata rows below. Pinned by
   * `invoice_detail_emits_currency_and_rate_metadata` on the Rust
   * side. */
  currency: Currency;
  /** PR-44ε / session-53 — MNB exchange rate per ADR-0037 §1.a +
   * §1.c (rate value) / C11 (precision). Decimal-as-string at
   * exactly 6 decimal places (`"405.230000"`); `null` iff
   * `currency === "HUF"`. The detail-modal renderer surfaces the
   * value as a meta-grid row only when non-null per the
   * conditional-render shape pinned by the SPA vitest. */
  exchange_rate: string | null;
  /** PR-44ε / session-53 — MNB source identifier per ADR-0037 §1.a
   * (printed-invoice field) + §2.a (literal `"MNB"`). `null` iff
   * `currency === "HUF"`. */
  exchange_rate_source: string | null;
  /** PR-44ε / session-53 — MNB rate publication date per ADR-0037
   * §1.a + §2.b (walk-back rule). ISO-8601 `YYYY-MM-DD`; `null`
   * iff `currency === "HUF"`. */
  exchange_rate_date: string | null;
  /** PR-44ε / session-53 — HUF-equivalent gross total per ADR-0037
   * §1.a + §1.c / C5. Whole forints (HUF has no sub-unit); `null`
   * iff `currency === "HUF"`. */
  huf_equivalent_total: number | null;
  /** PR-70 / ADR-0039 §2 — operational payment summary mirror of
   * [`InvoiceListItem.payment`]. Same wire shape on both list and
   * detail surfaces so one TS interface drives the SPA's chip
   * rendering. `null` for unpaid invoices. */
  payment: PaymentRecordSummary | null;
  /** PR-73 / ADR-0040 §addendum — denormalized bank-account snapshot.
   * `null` for pre-PR-73 / CLI-issued invoices. The
   * `InvoiceDetail.svelte` "Pay to" sub-section renders this when
   * non-null; the renderer falls back to "(no bank account on file)"
   * on `null`. */
  bank_account: BankAccountSnapshot | null;
  /** PR-82 — buyer-facing per-invoice global note ("Megjegyzés").
   * `null` when the operator did not annotate the invoice at
   * issuance. The detail modal renders this in a "Megjegyzés"
   * section so the operator previews what the buyer will see on
   * the printed PDF. NEVER on the NAV XML wire. */
  invoice_note: string | null;
  /** PR-82 — buyer-facing per-line notes. Empty array when no
   * line carries a note. Each entry is keyed by the original
   * line's zero-based `ordinal` and carries the line description
   * + the note text. The detail modal renders this beneath the
   * global note so the operator sees "Line 1 (Widget A): ...". */
  line_notes: LineNoteView[];
  /** PR-99 Item 5 — the three operator-meaningful invoice dates,
   * canonical YYYY-MM-DD strings. `null` for pre-PR-84 invoices that
   * never recorded the columns; the detail modal renders an em-dash
   * in that case. For new-issuance invoices all three are populated. */
  issue_date: string | null;
  payment_deadline: string | null;
  delivery_date: string | null;
}

/** PR-82 — one row in the detail-modal's per-line note list.
 * Mirrors `serve::LineNoteView`. */
export interface LineNoteView {
  ordinal: number;
  description: string;
  note: string;
}

/** `GET /health` response — `serve::HealthResponse`. */
export interface HealthResponse {
  ok: boolean;
  binary_hash: string;
  nav_xsd_version: string;
  /** S165 — `true` when the backend was compiled `--features
   * production`. Drives the Tenant-Settings invoice-number preview's
   * `TEST-` prefix (shown on dev/test builds, dropped on production). */
  is_production_build: boolean;
  /** S166 — `true` on a production build whose one-time first-launch
   * ceremony has not yet been acknowledged. While true, the SPA blocks
   * its main routes behind the `FirstProdLaunchModal`. Always `false` on
   * dev/test builds. */
  first_prod_launch_required: boolean;
}

export async function health(): Promise<HealthResponse> {
  return invoke<HealthResponse>("health");
}

/** `POST /health/acknowledge-first-prod-launch` response. */
export interface AcknowledgeFirstProdLaunchResponse {
  acknowledged_at: string;
}

/** S166 — record the operator's one-time consent to real fiscal
 * operation. Writes the touchfile + a permanent audit entry on the
 * backend; after it resolves, a fresh `health()` reports
 * `first_prod_launch_required: false`. */
export async function acknowledgeFirstProdLaunch(): Promise<AcknowledgeFirstProdLaunchResponse> {
  return invoke<AcknowledgeFirstProdLaunchResponse>("acknowledge_first_prod_launch");
}

export async function listInvoices(): Promise<InvoiceListItem[]> {
  return invoke<InvoiceListItem[]>("list_invoices");
}

/** S236 / PR-230b — pre-allocation invoice-draft wire shape. Mirrors
 * `apps/aberp/src/invoice_draft.rs::InvoiceDraft`. Surfaced in the
 * unified list as `state: "Draft"` and exposed standalone for the
 * detail / delete actions. */
export interface InvoiceDraftView {
  drf_id: string;
  tenant_id: string;
  partner_id: string;
  source_dispatch_id: string | null;
  source_wo_id: string | null;
  /** S255 / PR-244 — `Some(<quote_id>)` for a draft minted by the
   * quote-pickup route; `null` for the dispatch-spawn path. */
  source_quote_id: string | null;
  product_id: string;
  qty: string;
  notes: string | null;
  created_at: string;
}

export async function listInvoiceDrafts(): Promise<InvoiceDraftView[]> {
  return invoke<InvoiceDraftView[]>("list_invoice_drafts");
}

export async function getInvoiceDraft(drfId: string): Promise<InvoiceDraftView> {
  return invoke<InvoiceDraftView>("get_invoice_draft", { drfId });
}

export async function deleteInvoiceDraft(drfId: string): Promise<void> {
  return invoke<void>("delete_invoice_draft", { drfId });
}

/** ADR-0123 §D1 — issue an invoice FROM a draft, so the invoice records the
 * shipment it bills.
 *
 * Same body as {@link issueInvoice}: the draft carries partner / product /
 * qty but no price, currency, dates or bank, so the operator still supplies
 * the commercial terms. The provenance is the part they do NOT supply — the
 * server reads it off the draft row named in the path.
 *
 * Refuses (and issues nothing) when the draft is already promoted, does not
 * exist, or belongs to a different buyer than the one being billed. */
export async function promoteInvoiceDraft(
  drfId: string,
  body: IssueInvoiceRequest,
): Promise<IssueInvoiceResponse> {
  return invoke<IssueInvoiceResponse>("promote_invoice_draft", { drfId, body });
}

export async function getInvoice(invoiceId: string): Promise<InvoiceDetail> {
  return invoke<InvoiceDetail>("get_invoice", { invoiceId });
}

export async function getAudit(invoiceId: string): Promise<AuditEntryView[]> {
  return invoke<AuditEntryView[]>("get_audit", { invoiceId });
}

// ── S424 / session-424 — cross-domain audit-events screen ──────────────

/** Whole-ledger chain verdict (design §3.4). `verified` is the
 * genesis..head tamper-evidence; `first_divergence_seq` + `reason`
 * locate the first bad entry when it fails. */
export interface AuditChainStatus {
  verified: boolean;
  head_seq: number;
  first_divergence_seq: number | null;
  reason: string | null;
}

/** Pagination envelope. `next_cursor` is the seq to pass as `afterSeq`
 * for the next (older) page; `null` on the last page. */
export interface AuditPageInfo {
  returned: number;
  next_cursor: number | null;
  total_matched: number;
}

export interface AuditEventsResponse {
  events: AuditEventRow[];
  page: AuditPageInfo;
  chain: AuditChainStatus;
}

/** A single FULL audit entry (payload included) for the row-expand
 * drill-down — `serve::AuditEventDetailView`. The SPA redacts the
 * payload client-side before render. */
export interface AuditEventDetail {
  seq: number;
  kind: string;
  occurred_at: string;
  actor: string;
  subject: string | null;
  hash_ok: boolean;
  prev_hash_hex: string;
  entry_hash_hex: string;
  payload: unknown;
}

/** Query facets for [`listAuditEvents`]. All optional; the bridge
 * command omits absent params. */
export interface AuditEventsQuery {
  from?: string;
  to?: string;
  /** Comma-joined `EventKind::as_str()` values. */
  kinds?: string;
  /** Comma-joined domain prefixes (the chip's server-side filter). */
  domains?: string;
  subject?: string;
  operator?: string;
  q?: string;
  sort?: "seq" | "occurred_at";
  dir?: "asc" | "desc";
  afterSeq?: number;
  limit?: number;
  heartbeats?: boolean;
}

/** `GET /api/audit-events` — the filterable, paginated cross-domain
 * ledger view. List rows omit payloads (NAV XML blobs are MBs). */
export async function listAuditEvents(
  query: AuditEventsQuery = {},
): Promise<AuditEventsResponse> {
  return invoke<AuditEventsResponse>("list_audit_events", {
    from: query.from,
    to: query.to,
    kinds: query.kinds,
    domains: query.domains,
    subject: query.subject,
    operator: query.operator,
    q: query.q,
    sort: query.sort,
    dir: query.dir,
    afterSeq: query.afterSeq,
    limit: query.limit,
    heartbeats: query.heartbeats,
  });
}

/** `GET /api/audit-events/:seq` — the single FULL entry for row-expand. */
export async function getAuditEvent(seq: number): Promise<AuditEventDetail> {
  return invoke<AuditEventDetail>("get_audit_event", { seq });
}

// ── S429 — closed-loop calibration tab ─────────────────────────────────

/** `GET /api/calibration` — read-only Calibration page model. */
export async function getCalibration(): Promise<CalibrationOverview> {
  return invoke<CalibrationOverview>("get_calibration");
}

// ── S426 / ADR-0082 — DB snapshot tab ──────────────────────────────────

/** `GET /api/snapshots` response — `serve::SnapshotsListResponse`. */
export interface SnapshotsListResponse {
  store_dir: string;
  daemon_disabled: boolean;
  interval_secs: number;
  snapshots: SnapshotItem[];
}

/** `POST /api/snapshots/now` response. */
export interface SnapshotNowResponse {
  created: SnapshotItem;
}

/** `POST /api/snapshots/restore` response. */
export interface SnapshotRestoreResponse {
  restored_seq: number;
  target: string;
}

/** `GET /api/snapshots` — list managed snapshots (newest first). */
export async function listSnapshots(): Promise<SnapshotsListResponse> {
  return invoke<SnapshotsListResponse>("list_snapshots");
}

/** `POST /api/snapshots/now` — take one validated snapshot immediately. */
export async function snapshotNow(): Promise<SnapshotNowResponse> {
  return invoke<SnapshotNowResponse>("snapshot_now");
}

/** `POST /api/snapshots/restore` — guarded restore. The backend refuses
 * (rejected promise) without `confirm` or onto any live `~/.aberp` DB. */
export async function restoreSnapshot(
  selector: string,
  to: string,
  confirm: boolean,
): Promise<SnapshotRestoreResponse> {
  return invoke<SnapshotRestoreResponse>("restore_snapshot", {
    selector,
    to,
    confirm,
  });
}

/** PR-44ε.UI / session-58 — download the printed-invoice PDF as a
 * Blob suitable for triggering a browser save. The backend Tauri
 * command (`download_invoice_pdf`) wraps the loopback
 * `GET /invoices/<id>/pdf` route which streams `application/pdf`
 * bytes from `print_invoice::render_to_bytes`. The bytes cross the
 * Tauri boundary as a `Vec<u8>` (decoded SPA-side from Tauri's
 * default `Array<number>` shape into a `Uint8Array` for the
 * `Blob` constructor).
 *
 * Returns a `Blob` with MIME type `application/pdf`; the caller
 * (`InvoiceDetail.svelte`) uses `URL.createObjectURL` + a synthetic
 * `<a download>` click to surface the browser-native save dialog.
 * Errors propagate as the rejected promise per the existing
 * `getInvoice` / `getAudit` posture — the caller renders the
 * message inline. */
export async function downloadInvoicePdf(invoiceId: string): Promise<Blob> {
  const bytes = await invoke<number[]>("download_invoice_pdf", { invoiceId });
  return new Blob([new Uint8Array(bytes)], { type: "application/pdf" });
}

/** PR-44ζ / session-59 — wire request body for `POST /invoices/issue`.
 * Mirrors `serve::IssueInvoiceRequest` on the backend. The form-to-
 * body composer in `./issue-invoice.ts` turns the SPA form state into
 * this shape; pinned by `issue-invoice.test.ts`.
 *
 * PR-53 / session-73 — `supplier` removed from the wire shape. The
 * backend now reads seller identity from the per-tenant
 * `~/.aberp/<tenant>/seller.toml` (populated by the
 * SellerConfigWizard, PR-51). The Issue form no longer surfaces
 * seller inputs; the cross-cutting fix per Ervin's feedback that the
 * post-tenant-setup form was re-asking for already-saved values. */
/** PR-77 / session-101 — customer address sub-shape on the wire body.
 * Mirrors backend `issue_invoice::AddressJson` (camelCase via serde
 * rename). Required whenever the backend treats the buyer as a
 * Hungarian business (today: any well-formed tax number triggers the
 * DOMESTIC customerVatStatus path); preflight fires
 * `CustomerAddressMissing` when absent. The SPA's
 * `composeIssueInvoiceBody` reads `IssueInvoiceFormState`'s
 * customer-address fields and emits this block; the IssueInvoice form
 * itself populates the fields from the operator-selected partner via
 * `buyerFieldsFromPartner`. Country is `HU` for every supported buyer
 * today; closed-vocab country + non-Hungarian buyer support are
 * named-deferred. */
export interface CustomerAddressBody {
  countryCode: string;
  postalCode: string;
  city: string;
  street: string;
}

/** PR-97 / ADR-0048 — closed-vocab buyer-kind discriminator wire mirror.
 * Mirrors backend `nav_xml::CustomerVatStatus` (serde PascalCase).
 * ADR-0102 wires `Other` (foreign-EU business) end-to-end: the SPA
 * enables the Külföldi radio option and shows a required
 * `communityVatNumber` input; the backend preflight requires + validates
 * the EU VAT number and binds the intra-Community 0% VAT kinds to this
 * status. The non-EU third-state-tax-id sub-shape stays named-deferred
 * (ADR-0102 §8.1). */
export type CustomerVatStatusBody = "Domestic" | "PrivatePerson" | "Other";

/** ADR-0101 — per-line VAT rate-kind wire mirror. Mirrors the backend
 * `aberp_billing::VatRateKind` (serde PascalCase). Only the five OPERATOR-
 * SELECTABLE kinds appear here: `Percent` (the default numeric path) plus
 * the four Ervin-confirmed non-`Percent` kinds Session 2 opened —
 * `AamExempt` (alanyi adómentesség), `DomesticReverseCharge` (belföldi
 * fordított adózás), `IntraCommunityGoods` (Közösségen belüli
 * termékértékesítés, 0%), and `IntraCommunityServiceReverse` (Közösségen
 * belüli, fordított adózású szolgáltatás).
 *
 * The backend enum ALSO knows eight named-deferred kinds (TAM/EAM/…), but
 * the SPA deliberately does NOT expose them — they are not issuable
 * (preflight rejects `VatRateKindNotSupportedYet`), so surfacing them in a
 * selector would be a dead option. If the operator's data ever carries one
 * (it can't through this form), the backend rejects it loudly. */
export type VatRateKindBody =
  | "Percent"
  | "AamExempt"
  | "DomesticReverseCharge"
  | "IntraCommunityGoods"
  | "IntraCommunityServiceReverse";

export interface IssueInvoiceRequest {
  customer: {
    /** PR-97 / ADR-0048 — closed-vocab buyer kind. Optional on the
     * wire so pre-PR-97 callers (CLI / fixtures) still type-check;
     * backend serde defaults to `"Domestic"` when absent, preserving
     * the pre-PR-97 implicit posture. */
    vatStatus?: CustomerVatStatusBody;
    /** PR-97 / ADR-0048 (Ervin override 1) — saved-partner id when
     * the operator picked a buyer via the typeahead. `null` (or
     * absent) for one-off buyers and CLI callers. When provided, the
     * backend increments `partners.issued_invoice_count` in the same
     * tx, which flips `has_issued_invoices` true and locks
     * `tax_number` + `customer_vat_status` in the PartnerForm. */
    partnerId?: string | null;
    /** PR-97 / ADR-0048 — empty string for `PrivatePerson` buyers
     * (the SPA's disabled-input emits `""` verbatim); well-formed
     * `xxxxxxxx-y-zz` for `Domestic`. Held as `string` (not
     * `string | null`) for wire-compat with pre-PR-97 fixtures. */
    taxNumber: string;
    /** ADR-0102 — EU community VAT number for an `Other` (foreign-EU
     * business) buyer, snapshotted onto the wire body from the picked
     * partner's `eu_vat_number`. Optional: the SPA composer emits it
     * ONLY for `Other` buyers; the backend serde-defaults absent to
     * `None` (Domestic path) for byte-identical backward-compat.
     * Preflight requires + structurally-validates it under `Other`. */
    communityVatNumber?: string;
    name: string;
    /** PR-77 / session-101 — full customer address; required for any
     * Hungarian-business buyer (the DOMESTIC customerVatStatus branch).
     * PR-97 / ADR-0048 — optional under PrivatePerson (NAV wire layer
     * permits absence; printed-PDF rule lives at the render boundary).
     * Optional on the TS surface so pre-PR-77 callers still type-check;
     * the backend's preflight rejects an absent or partially-blank
     * address only when the buyer is Domestic. */
    address?: CustomerAddressBody;
  };
  lines: Array<{
    description: string;
    /** S157 — canonical dot-decimal quantity string (e.g. `"1.5"`). The
     * backend's `LineJson.quantity: Decimal` accepts this string (C11
     * Decimal-as-string wire convention, as `exchange_rate` uses). */
    quantity: string;
    unitPrice: number;
    vatRatePercent: number;
    /** ADR-0101 — per-line VAT rate-kind discriminant. Optional on the
     * wire so pre-0101 callers (CLI / fixtures) still type-check; the
     * backend's serde `#[serde(default)]` resolves an absent value to
     * `"Percent"` (byte-identical backward-compat). The SPA always emits
     * an explicit value so the operator's VAT-type choice rides on the
     * audit trail. For any non-`Percent` kind the backend forces the line
     * VAT to 0 (the composer also sends `vatRatePercent: 0`). */
    vatRateKind?: VatRateKindBody;
    /** PR-82 — buyer-facing per-line note ("Megjegyzés"). Optional;
     * the SPA emits `null` for unannotated lines so the backend
     * sees a clean "no note" signal. NEVER reaches the NAV
     * InvoiceData XML — recipient-facing only. */
    note?: string | null;
    /** S159 — the line's unit of measure, stamped from the picked
     * product (PR-100 picker). `null` for one-off freetext lines the
     * operator typed without picking a product; the backend's emit
     * falls back to `<unitOfMeasure>PIECE</...>`. A `Nav` token emits
     * that token; an `Own` label emits `OWN` + `<unitOfMeasureOwn>`.
     * Wire form is the Rust internally-tagged serde shape — see
     * [`ProductUnit`]. */
    unit?: ProductUnit | null;
  }>;
  currency: Currency;
  /** Optional series code; backend defaults to `"INV-default"` when
   * omitted. Kept opt-in so the SPA form does not have to expose a
   * series-picker on the first cut. */
  series?: string;
  /** PR-73 / ADR-0040 §addendum — operator-selected bank account id
   * (the `bnk_<26-char>` deterministic value from `listSellerBanks`).
   * `null` (or absent) → backend falls back to the per-currency
   * default. The SPA's bank picker defaults to the currency's
   * `is_default: true` entry and lets the operator switch to any
   * other entry for that currency. */
  bankAccountId?: string | null;
  /** PR-82 — buyer-facing per-invoice global note ("Megjegyzés").
   * Optional; `null` when the operator left the textarea blank. The
   * backend persists it on `invoice.invoice_note` and stamps it on
   * the audit payload; the printed PDF + SPA detail view render it
   * for buyer + operator preview. NEVER on the NAV XML wire. */
  invoiceNote?: string | null;
  /** PR-84 — operator-supplied payment deadline (Fizetési határidő),
   * canonical `YYYY-MM-DD`. Resolved absolute date from the form's
   * bidirectional offset/absolute pair. Optional on the wire so
   * pre-PR-84 callers keep type-checking; the backend defaults to the
   * server-stamped issue date when absent. */
  paymentDeadline?: string | null;
  /** PR-84 — operator-supplied delivery / fulfillment date
   * (Teljesítési dátum), canonical `YYYY-MM-DD`. REGULATORY: this is
   * what the NAV emit writes as `<invoiceDeliveryDate>`. Optional on
   * the wire for the same pre-PR-84 back-compat reason. */
  deliveryDate?: string | null;
  /** PR-84 — audit discriminant for the delivery-date choice's
   * comfort-zone classification. `null` for in-range (default operator
   * path, no audit flag); `"BeforeInvoiceDate"` /
   * `"AfterPaymentDeadline"` carry the operator's confirmed out-of-
   * range choice verbatim. The backend persists this on the
   * `InvoiceDraftCreated` audit payload so the tamper-evident
   * regulatory trail records every override. */
  deliveryDateOverride?: "BeforeInvoiceDate" | "AfterPaymentDeadline" | null;
  /** PR-92 / ADR-0047 — operator's per-invoice opt-out of the
   * default-on auto-send-to-buyer. The SPA's IssueInvoice form renders
   * a checkbox defaulted to `true` so silence-by-omission can never
   * suppress a send. Operator flips it `false` to suppress this
   * invoice's auto-send; the manual send button on InvoiceDetail
   * stays available either way. Optional on the wire; the backend
   * defaults to `true` when absent. */
  emailBuyerOnIssue?: boolean | null;
  /** PR-99 Item 4 Part B — operator's per-invoice opt-out of the
   * default-on auto-submit-to-NAV-on-issue. Mirrors the email toggle's
   * semantics: bound to a default-`true` checkbox on the IssueInvoice
   * form so silence-by-omission lands every invoice with NAV inside the
   * same operator session that issued it. When `true` AND issuance
   * succeeds, the backend fires the same path the manual `POST
   * /api/invoices/:id/submit` route hits (no body bypass; identical
   * audit-ledger footprint). When `false` the operator handles submit
   * manually from InvoiceDetail later. Optional on the wire; absent
   * defaults to `true`. */
  submitToNavOnIssue?: boolean | null;
  /** S160 / ADR-0050 — operator-selected payment method (Fizetési mód).
   * Closed-vocab NAV `paymentMethodType` mirror; the wire value is the
   * bare NAV token (`"TRANSFER"`, `"CASH"`, …). Optional on the wire so
   * pre-S160 callers / CLI still type-check; the backend's
   * `#[serde(default)]` resolves an absent value to `"TRANSFER"`,
   * preserving the pre-S160 hardcoded emit. See [`InvoicePaymentMethod`]. */
  paymentMethod?: InvoicePaymentMethod;
  /** PR-203 / S203 — operator-typed per-invoice email recipient override
   * ("Email-címzett(ek)"). Comma-separated address list (the canonical
   * `", "` shape the backend already emits for `partner.contact_email`).
   * `null` / absent → the send-path resolver falls back to the partner
   * master record's `contact_email`. Validated server-side at
   * `validate_issue_request`; a malformed value surfaces as 400 BEFORE
   * the issuance commits. Editing this field NEVER writes back to the
   * partner master — it is a one-off per-invoice override. */
  emailRecipientOverride?: string | null;
}

/** S160 / ADR-0050 — per-invoice payment method (Fizetési mód). Mirror
 * of the Rust `aberp_billing::PaymentMethod` closed-vocab enum, whose
 * `#[serde(rename_all = "SCREAMING_SNAKE_CASE")]` puts the bare NAV token
 * on the wire. Distinct from the operational mark-as-paid
 * [`PaymentMethod`] (PR-70 / ADR-0039) — that records HOW a payment was
 * received after issuance; THIS is the NAV `<paymentMethod>` snapshot on
 * the invoice itself. NAV's `paymentMethodType` is closed with NO
 * free-text companion, so `"OTHER"` (Egyéb) is the catch-all — there is
 * no `paymentMethodOwn`. The label table lives in `payment-method.ts`. */
export type InvoicePaymentMethod =
  | "TRANSFER"
  | "CASH"
  | "CARD"
  | "VOUCHER"
  | "OTHER";

/** PR-92 / ADR-0047 — wire shape for the per-invoice email send
 * outcome, surfaced on both the issue response (auto-send) and the
 * manual `POST /api/invoices/:id/email` response. */
export interface EmailRouteOutcome {
  /** Closed-vocab: `"succeeded"` | `"failed"`. */
  outcome: "succeeded" | "failed";
  /** Recipient address actually used (or attempted). */
  recipient: string;
  /** Closed-vocab error class on failure; absent on success. */
  error_class?:
    | "transport"
    | "tls"
    | "auth"
    | "recipient_rejected"
    | "compose"
    | "other";
  /** Operator-readable detail on failure; absent on success. */
  error_detail?: string;
  /** `true` for auto-send-after-issue; `false` for manual button. */
  auto: boolean;
  /** `true` iff the NAV XML rode alongside the PDF. */
  attached_xml: boolean;
}

/** PR-44ζ / session-59 — wire response body for `POST /invoices/issue`.
 * Mirrors `serve::IssueInvoiceResponse` on the backend. The SPA reads
 * `invoice_id` to open the detail modal at the just-issued invoice. */
export interface IssueInvoiceResponse {
  invoice_id: string;
  invoice_number: string;
  state: InvoiceState;
  /** PR-92 — outcome of the default-on auto-send. Present iff the
   * operator left the toggle on; absent when toggled off. */
  email?: EmailRouteOutcome;
}

/** PR-44ζ / session-59 — POST the SPA-composed request body to the
 * backend's `/invoices/issue` route via the matching Tauri command.
 * Errors propagate as the rejected promise; the caller renders the
 * message inline (no toast component per A157 precedent). */
export async function issueInvoice(
  body: IssueInvoiceRequest,
): Promise<IssueInvoiceResponse> {
  return invoke<IssueInvoiceResponse>("issue_invoice", { body });
}

/** PR-44η / session-60 — wire response body for
 * `POST /invoices/<id>/submit`. Mirrors `serve::SubmitInvoiceResponse`.
 * The SPA reads `transaction_id` to flash a success state and `state`
 * to flip the chip without an extra `getInvoice` roundtrip. */
export interface SubmitInvoiceResponse {
  invoice_id: string;
  transaction_id: string;
  state: InvoiceState;
  entries_verified: number;
}

/** PR-44η / session-60 — wire response body for
 * `POST /invoices/<id>/poll-ack`. Mirrors `serve::PollAckResponse`.
 * `state` reflects the terminal lifecycle label (`Finalized` /
 * `Rejected` on a clean terminus; `Submitted` when the loop hit a
 * stuck variant — the operator-visible reason is in `diagnostic`).
 * `attempts_made` lets the SPA render "after N attempts" verbatim. */
export interface PollAckResponse {
  invoice_id: string;
  state: InvoiceState;
  attempts_made: number;
  transaction_id: string;
  diagnostic: string | null;
  entries_verified: number;
}

/** PR-44η / session-60 — POST the SPA's "Submit to NAV" button to
 * the backend's `/invoices/<id>/submit` route via the matching Tauri
 * command. No body — the backend resolves the on-disk NAV XML +
 * supplier tax number from the audit ledger server-side. Errors
 * propagate as the rejected promise (including the typed 409 body
 * for precondition mismatch); the caller renders the message inline
 * (no toast component per A157). */
export async function submitInvoice(
  invoiceId: string,
): Promise<SubmitInvoiceResponse> {
  return invoke<SubmitInvoiceResponse>("submit_invoice_to_nav", {
    invoiceId,
  });
}

/** PR-59 / session-79 — one parsed `<technicalValidationMessages>` block
 * from NAV's `GeneralErrorResponse`. NAV emits one of these per validation
 * rule that fired against the request; a 400 typically carries 3-10. The
 * shape mirrors NAV's OSA 3.0 schema:
 *
 *   - `result_code` — `<validationResultCode>`: `"ERROR"` or `"WARN"`.
 *   - `error_code`  — `<validationErrorCode>`: machine-readable code.
 *   - `message`     — Hungarian-localized human description.
 *   - `tag`         — XPath / element name the rule fired on.
 *
 * Each field is nullable because NAV occasionally omits fields for
 * envelope-level rules. Mirrors `serve::TechnicalValidationBody`. */
export interface NavTechnicalValidation {
  result_code: string | null;
  error_code: string | null;
  message: string | null;
  tag: string | null;
}

/** PR-58 / session-78 — typed shape for the backend's
 * `nav_upstream_fault` JSON body (HTTP 502). Returned by
 * `POST /invoices/:id/submit` when NAV's `tokenExchange` rejects the
 * request at the HTTP layer (signature mismatch, IP not whitelisted,
 * expired technical-user password, etc.). The `fault_code` /
 * `fault_message` pair is NAV's parsed top-level diagnostic (Hungarian-
 * localized message when present); `raw_body_preview` is a prefix of
 * the verbatim response body as a fallback when parsing did not find a
 * typed pair. Mirrors `serve::NavUpstreamFaultBody`.
 *
 * PR-59 / session-79 — added `technical_validations`. For NAV's most
 * common 400 (`fault_code=INVALID_REQUEST`) the top-level wrapper is
 * generic; the per-rule diagnostic NAV actually emits lives inside the
 * `<technicalValidationMessages>` array. The SPA's invoice-detail
 * modal renders the list below the top-level fault headline. */
export interface NavUpstreamFault {
  error: "nav_upstream_fault";
  status: number;
  fault_code: string | null;
  fault_message: string | null;
  technical_validations: NavTechnicalValidation[];
  raw_body_preview: string;
}

/** PR-58 / session-78 — best-effort extract a [`NavUpstreamFault`] from
 * the error string the Tauri forwarder produces on a non-2xx response.
 * `forward_post` stringifies non-success responses as
 * `"backend returned <status> for <path>: <body>"`; this helper finds
 * the JSON tail, parses it, and returns the typed shape only if the
 * `error` discriminator is `"nav_upstream_fault"`. Returns `null` for
 * everything else (plain 4xx error_body, network failure, non-JSON
 * trailer) so the caller can fall through to its existing string-
 * rendering path. */
export function parseNavUpstreamFault(message: string): NavUpstreamFault | null {
  const brace = message.indexOf("{");
  if (brace < 0) return null;
  try {
    const parsed: unknown = JSON.parse(message.slice(brace));
    if (
      typeof parsed === "object" &&
      parsed !== null &&
      (parsed as { error?: unknown }).error === "nav_upstream_fault"
    ) {
      const fault = parsed as NavUpstreamFault;
      // PR-59 / session-79 — the backend sends an empty array for the
      // no-technical-validations case, but a pre-PR-59 backend (or a
      // future schema regression) might omit the field entirely.
      // Normalise to `[]` so consumers can iterate without null-checks.
      if (!Array.isArray(fault.technical_validations)) {
        fault.technical_validations = [];
      }
      return fault;
    }
  } catch {
    // Not JSON — caller renders the raw string.
  }
  return null;
}

/** PR-44η / session-60 — POST the SPA's "Poll ack now" button to the
 * backend's `/invoices/<id>/poll-ack` route via the matching Tauri
 * command. No body — the backend resolves the NAV transactionId
 * from the audit ledger server-side. Errors propagate as the
 * rejected promise; the caller renders the message inline. */
export async function pollAck(invoiceId: string): Promise<PollAckResponse> {
  return invoke<PollAckResponse>("poll_ack", { invoiceId });
}

/** PR-47α / session-64 — wire response body for
 * `POST /api/invoices/<id>/storno`. Mirrors `serve::StornoInvoiceResponse`.
 * `invoice_id` + `invoice_number` identify the NEW storno (the operator
 * already has the base in the modal); `state` is the BASE's new state
 * after this route — always `Storno` per ADR-0036 §3. */
export interface StornoInvoiceResponse {
  invoice_id: string;
  invoice_number: string;
  state: InvoiceState;
  modification_index: number;
  entries_verified: number;
}

/** PR-83 — wire request body for `POST /api/invoices/<id>/storno`.
 * Mirrors `serve::StornoInvoiceRequest`. The optional
 * `stornoReason` is the buyer-facing "Sztornó indoka / Storno reason"
 * the operator types into the inline storno confirm panel — it
 * persists onto the storno's own `invoice_note` column and renders on
 * the printed PDF / future email body. NEVER carried into the NAV
 * InvoiceData XML — recipient-facing only. */
export interface StornoInvoiceRequest {
  /** Operator-typed buyer-facing reason for the cancellation. `null`
   * when the operator did not type one — pre-PR-83 callers and the
   * "leave blank" case both wire as `null`. The backend trims +
   * normalises empty-after-trim to `null` as a single rule shared
   * with PR-82's `blankToNull` normalisation. */
  stornoReason: string | null;
}

/** PR-47α / session-64 — POST the SPA's "Cancel invoice (storno)"
 * button to the backend's `/api/invoices/<id>/storno` route via the
 * matching Tauri command. The backend resolves the operator's
 * original invoice JSON from the side-stored input.json file written
 * at issuance time per A174.
 *
 * PR-83 — the body now carries an optional buyer-facing storno
 * reason. Callers that pass an empty body OR `{ stornoReason: null }`
 * preserve the pre-PR-83 behaviour (no buyer note); a non-null
 * `stornoReason` lands on the storno's `invoice_note` column and
 * surfaces on the printed PDF.
 *
 * Errors propagate as the rejected promise (including the typed 409
 * body for precondition mismatch); the caller renders the message
 * inline (no toast component per A157). */
export async function cancelInvoiceStorno(
  invoiceId: string,
  body: StornoInvoiceRequest = { stornoReason: null },
): Promise<StornoInvoiceResponse> {
  return invoke<StornoInvoiceResponse>("cancel_invoice_storno", {
    invoiceId,
    body,
  });
}

/** PR-47β / session-65 — wire request body for
 * `POST /api/invoices/<id>/modification`. Mirrors
 * `serve::ModificationInvoiceRequest`. Shape is the
 * [`IssueInvoiceRequest`] fields plus an operator-supplied
 * `modificationDate` per ADR-0024 §1 (canonical `YYYY-MM-DD`; no
 * silent today-default). The `currency` MUST match the base invoice's
 * stored currency per ADR-0037 §4 invariant C6 — the SPA's form locks
 * the dropdown to the base's currency; the backend additionally
 * enforces a 400 if the body's currency differs (defence in depth
 * against a curl bypass). */
export interface ModificationInvoiceRequest {
  customer: {
    /** PR-97 / ADR-0048 — same `vatStatus` posture as the fresh
     * issuance path. The modification's customer block is full-replace
     * per ADR-0024 §4 and inherits the base invoice's buyer kind. */
    vatStatus?: CustomerVatStatusBody;
    taxNumber: string;
    /** ADR-0102 — inherited EU community VAT number for an `Other`
     * buyer. In-app modification of a non-`Percent` (EU-0) base is
     * blocked backend-side, but an `Other` + `Percent` base is
     * modifiable, so the number must round-trip on the wire. */
    communityVatNumber?: string;
    name: string;
    /** PR-77 / session-101 — same address surface as
     * [`IssueInvoiceRequest.customer.address`]. The modification's
     * customer block is full-replace per ADR-0024 §4 and the address
     * field is required for any Hungarian-business buyer. */
    address?: CustomerAddressBody;
  };
  lines: Array<{
    description: string;
    /** S157 — canonical dot-decimal quantity string (e.g. `"1.5"`); see
     * [`IssueInvoiceRequest.lines`]. */
    quantity: string;
    unitPrice: number;
    vatRatePercent: number;
  }>;
  currency: Currency;
  /** ADR-0024 §1 — operator-supplied `YYYY-MM-DD`. Frozen onto the
   * `InvoiceModificationIssued` audit payload at issuance time. */
  modificationDate: string;
  /** Optional series code; backend defaults to `"INV-default"` when
   * omitted. Same posture as [`IssueInvoiceRequest.series`]. */
  series?: string;
  /** PR-203 / S203 — per-modification email recipient override. The
   * SPA's modification form pre-fills from the base's stored value (via
   * `GET /issuance-input`) but the operator can edit per-modification.
   * `null` / absent → resolver falls back to the partner master record.
   * Same wire shape as [`IssueInvoiceRequest.emailRecipientOverride`]. */
  emailRecipientOverride?: string | null;
}

/** PR-47β / session-65 — wire response body for
 * `POST /api/invoices/<id>/modification`. Mirrors
 * `serve::ModificationInvoiceResponse`. `invoice_id` + `invoice_number`
 * identify the NEW modification; `state` is the BASE's new state
 * after this route — always `Amended` per ADR-0036 §3. */
export interface ModificationInvoiceResponse {
  invoice_id: string;
  invoice_number: string;
  state: InvoiceState;
  modification_index: number;
  entries_verified: number;
}

/** PR-47β / session-65 — POST the SPA's "Amend invoice (modification)"
 * button to the backend's `/api/invoices/<id>/modification` route via
 * the matching Tauri command. Unlike storno, the body IS operator-
 * edited (full corrected invoice content + `modificationDate`).
 * Errors propagate as the rejected promise (including the typed 400
 * body for C6 currency mismatch and the typed 409 for precondition
 * mismatch); the caller renders the message inline per A157. */
export async function amendInvoiceModification(
  invoiceId: string,
  body: ModificationInvoiceRequest,
): Promise<ModificationInvoiceResponse> {
  return invoke<ModificationInvoiceResponse>("amend_invoice_modification", {
    invoiceId,
    body,
  });
}

/** PR-70 / ADR-0039 — wire request body for
 * `POST /api/invoices/<id>/mark-paid`. Mirrors
 * `serve::MarkPaidRequest` on the backend. `currency` MUST match the
 * invoice's stored currency per ADR-0039 §3; the SPA pre-locks the
 * form's currency display to the invoice's currency and the backend
 * additionally rejects with 400 on mismatch as defence-in-depth. */
export interface MarkPaidRequest {
  /** Operator-supplied payment date — canonical YYYY-MM-DD. Defaults
   * to today on the SPA form; the backend additionally validates the
   * string with `time::Date::parse` and rejects with 400 on malformed
   * input per CLAUDE.md rule 12. */
  paid_at: string;
  /** Amount paid in the invoice's stored minor-unit form. Defaults
   * to the invoice's `total_gross` on the SPA form; the operator
   * may override for partial-payment-recorded-as-full edge cases
   * (v1 records the operator-supplied amount verbatim — partial
   * payments as a typed lifecycle are out of scope per the session-92
   * brief). */
  amount_minor: number;
  /** Must equal the invoice's stored currency. */
  currency: Currency;
  /** Closed-vocab payment method. */
  method: PaymentMethod;
  /** Optional free-form operator reference (bank txn id, cheque
   * number, etc.). Empty / whitespace-only is normalised to `null`
   * server-side. */
  reference?: string | null;
}

/** PR-70 / ADR-0039 — wire response body for
 * `POST /api/invoices/<id>/mark-paid` on the success path. */
export interface MarkPaidResponse {
  invoice_id: string;
  /** The just-appended payment record echoed back so the SPA can
   * render the Paid chip + detail immediately without a follow-up
   * `getInvoice` round-trip. */
  payment: PaymentRecordSummary;
  entries_verified: number;
}

/** PR-70 / ADR-0039 — wire response body for the `409 Conflict`
 * already-paid arm. Carries the existing payment record verbatim
 * so the SPA can render "this invoice was already paid on X by Y"
 * inline rather than surfacing a generic conflict. The
 * `parseAlreadyPaidError` helper below extracts this shape from
 * the Tauri forwarder's stringified error message. */
export interface AlreadyPaidErrorBody {
  error: "already_paid";
  message: string;
  payment: PaymentRecordSummary;
}

/** PR-70 / ADR-0039 — best-effort extract an [`AlreadyPaidErrorBody`]
 * from the error string the Tauri forwarder produces on a non-2xx
 * response. Returns the typed body only if the `error` discriminator
 * is `"already_paid"`; returns `null` for everything else so the
 * caller can fall through to its generic-error-rendering path. Same
 * posture as `parseNavUpstreamFault` above. */
export function parseAlreadyPaidError(
  message: string,
): AlreadyPaidErrorBody | null {
  const brace = message.indexOf("{");
  if (brace < 0) return null;
  try {
    const parsed: unknown = JSON.parse(message.slice(brace));
    if (
      typeof parsed === "object" &&
      parsed !== null &&
      (parsed as { error?: unknown }).error === "already_paid"
    ) {
      return parsed as AlreadyPaidErrorBody;
    }
  } catch {
    // Not JSON — caller renders the raw string.
  }
  return null;
}

/** PR-70 / ADR-0039 — POST the SPA's "Mark as paid" button to the
 * backend's `/api/invoices/<id>/mark-paid` route via the matching
 * Tauri command. Errors propagate as the rejected promise (including
 * the typed 409 body for already-paid and the typed 400 for
 * currency-mismatch / invalid-date); the caller renders the message
 * inline per A157. */
export async function markInvoicePaid(
  invoiceId: string,
  body: MarkPaidRequest,
): Promise<MarkPaidResponse> {
  return invoke<MarkPaidResponse>("mark_invoice_paid", {
    invoiceId,
    body,
  });
}

/** PR-47β / session-65 — GET the operator's original
 * [`IssueInvoiceRequest`]-shaped body side-stored at issuance time
 * (per A174). The SPA's modification modal calls this on open to
 * pre-fill its form so the operator edits in place rather than
 * retyping the entire invoice. On 404 (CLI-issued invoice or
 * pre-PR-47α SPA-issued) the promise rejects with the backend's
 * loud-fail message; the caller catches and falls back to an empty
 * form with an explanatory banner. */
export async function getIssuanceInput(
  invoiceId: string,
): Promise<IssueInvoiceRequest> {
  return invoke<IssueInvoiceRequest>("get_issuance_input", { invoiceId });
}

/** PR-45a / session-61 — boot lifecycle status the Tauri shell
 * exposes so the SPA can render a loading / error pane instead of
 * sitting blank while `aberp serve` cold-boots. PR-46α / session-62
 * extended the union with `"needs-setup"` for the first-run
 * NAV-credentials wizard. Four states:
 *
 *   - `"starting"`: the backend subprocess is mid-spawn / mid-
 *     handshake. SPA renders the loading pane with recent log lines.
 *   - `"needs-setup"`: the backend's handshake reported an empty
 *     keychain. SPA renders the first-run setup wizard (four-field
 *     form → POST /api/setup-nav-credentials → flip to ready).
 *   - `"ready"`: the handshake parsed, the backend is reachable. SPA
 *     mounts its normal screens.
 *   - `"failed"`: boot errored out. `error` carries the message;
 *     SPA renders the error pane with a Retry button.
 *
 * Wire form is the lower-case string emitted by
 * `aberp-ui::commands::get_boot_status` on the Rust side; the SPA
 * reads it strictly via this typed union so a backend drift surfaces
 * at `npm run check`. */
export type BootStatus =
  | "starting"
  | "needs-setup"
  | "needs-seller-config"
  | "ready"
  | "failed";

/** PR-45a / session-61 — boot lifecycle snapshot, mirrors the Tauri
 * shell's `get_boot_status` JSON body. `error` is `null` unless
 * `status === "failed"`. `recent_logs` is the bounded ring buffer
 * of backend stderr lines (oldest first; capped at 20 entries on
 * the Rust side via `RECENT_LOGS_CAP`). */
export interface BootStatusResponse {
  status: BootStatus;
  error: string | null;
  recent_logs: string[];
}

/** PR-45a / session-61 — read the boot lifecycle snapshot. The SPA
 * polls this until `status !== "starting"`. */
export async function getBootStatus(): Promise<BootStatusResponse> {
  return invoke<BootStatusResponse>("get_boot_status");
}

/** PR-45a / session-61 — re-invoke `boot_backend` after a Failed
 * boot. The Retry button on the SPA's error pane calls this. The
 * command returns immediately; the SPA continues polling
 * `getBootStatus` and re-renders against the lifecycle that follows. */
export async function retryBoot(): Promise<void> {
  await invoke<void>("retry_boot");
}

/** PR-46α / session-62 — wire request body for the first-run setup
 * wizard. Mirrors the Rust-side
 * `serve::SetupNavCredentialsRequest` (snake_case JSON fields). The
 * SPA composer in `./setup-credentials.ts` builds this shape from
 * the four form fields. */
export interface SetupNavCredentialsRequest {
  technical_user_login: string;
  technical_user_password: string;
  xml_sign_key: string;
  xml_change_key: string;
}

/** PR-46α / session-62 — wire response body for the setup route on
 * the happy path. The Rust side returns `{ "state": "ready" }`; the
 * SPA reads this to confirm the keychain write landed before
 * re-rendering. */
export interface SetupNavCredentialsResponse {
  state: "ready";
}

/** PR-46α / session-62 — POST the SPA's first-run wizard form to the
 * backend's `/api/setup-nav-credentials` route via the matching
 * Tauri command. On success the backend has written all four
 * credential entries to the OS keychain AND flipped its boot state
 * to Ready (or to NeedsSellerConfig if seller.toml is still missing
 * — PR-51 / session-71 chained-wizard posture); the Tauri shell
 * mirrors that transition. Errors propagate as the rejected promise
 * (the typed 400 validation body surfaces verbatim so the SPA renders
 * the operator-actionable inline message per A157). */
export async function setupNavCredentials(
  body: SetupNavCredentialsRequest,
): Promise<SetupNavCredentialsResponse> {
  return invoke<SetupNavCredentialsResponse>("setup_nav_credentials", { body });
}

/** PR-51 / session-71 — wire request body for the seller-config
 * wizard. Mirror of the Rust-side `serve::SetupSellerInfoRequest`.
 * Address + optional bank as flat sub-objects so the SPA's form
 * state maps 1:1 to the wire shape with no per-field renaming. */
export interface SetupSellerInfoRequest {
  legal_name: string;
  tax_number: string;
  eu_vat_number: string | null;
  address: {
    country_code: string;
    postal_code: string;
    city: string;
    street: string;
  };
  bank: {
    account_number: string | null;
    iban: string | null;
    name: string | null;
    swift_bic: string | null;
  };
}

/** PR-51 / session-71 — wire response body for the seller-info setup
 * route on the happy path. Backend returns `{ "state": "ready" }`;
 * the Tauri shell reads it to flip its boot-state mirror. */
export interface SetupSellerInfoResponse {
  state: "ready";
}

/** PR-51 / session-71 — per-field error from the typed 400 body. The
 * `field` matches the wizard composer's camelCase form-field name so
 * the SPA can highlight the offending input without a lookup table. */
export interface SetupSellerInfoFieldError {
  field: string;
  message: string;
}

/** PR-51 / session-71 — typed 400 body. The SPA's wizard parses this
 * out of the rejected-promise message and renders a per-field inline
 * error for each entry. */
export interface SetupSellerInfoErrorBody {
  error: "validation_failed";
  fields: SetupSellerInfoFieldError[];
}

/** PR-51 / session-71 — POST the SellerConfigWizard form to the
 * backend's `/api/setup-seller-info` route via the matching Tauri
 * command. On success the backend has written
 * `~/.aberp/<tenant>/seller.toml` and flipped its boot state to
 * Ready. Errors (typed 400 validation, 500 atomic-write failure)
 * propagate as the rejected promise. */
export async function setupSellerInfo(
  body: SetupSellerInfoRequest,
): Promise<SetupSellerInfoResponse> {
  return invoke<SetupSellerInfoResponse>("setup_seller_info", { body });
}

/** PR-53 / session-73 — wire response body for the new read-side
 * counterpart `GET /api/seller-info`. Mirror of the request shape
 * `SetupSellerInfoRequest` minus the wrapping — used by the SPA's
 * Tenant Settings page to pre-fill the form with the current saved
 * values. */
export interface SellerInfoResponse {
  legal_name: string;
  tax_number: string;
  eu_vat_number: string | null;
  address: {
    country_code: string;
    postal_code: string;
    city: string;
    street: string;
  };
  bank: {
    account_number: string | null;
    iban: string | null;
    name: string | null;
    swift_bic: string | null;
  };
}

/** PR-53 / session-73 — fetch the saved seller-info for the Tenant
 * Settings page. The backend route requires the backend to be in
 * `Ready` (the wizard chain ensures it is by the time the SPA reaches
 * the settings screen); the promise rejects on 404 (file missing) and
 * 503 (boot state pre-Ready). */
export async function getSellerInfo(): Promise<SellerInfoResponse> {
  return invoke<SellerInfoResponse>("get_seller_info");
}

/** PR-53 / session-73 — per-item presence flags for the four NAV
 * credential artifacts. The `login_value` field carries the operator-
 * visible login string; the other three values are NEVER returned
 * (presence-bool only). The SPA's NAV Credentials settings page reads
 * this to render the four rows + the Rotate buttons. */
export interface NavCredentialsStatusResponse {
  login: boolean;
  password: boolean;
  sign_key: boolean;
  change_key: boolean;
  login_value: string | null;
}

/** PR-53 / session-73 — fetch the four NAV credential presence flags
 * + the login value for the Settings page. */
export async function getNavCredentialsStatus(): Promise<NavCredentialsStatusResponse> {
  return invoke<NavCredentialsStatusResponse>("get_nav_credentials_status");
}

/** PR-53 / session-73 — wire request body for the single-slot rotate
 * route. `item` is one of the four operator-readable slugs (`login`,
 * `password`, `sign_key`, `change_key`); `new_value` is the new
 * secret. The login slug also flows through the same route since the
 * operator may rotate it independently. */
export interface RotateNavCredentialRequest {
  item: "login" | "password" | "sign_key" | "change_key";
  new_value: string;
}

/** PR-53 / session-73 — typed response body for the single-slot
 * rotate route. `ok` is always `true` on the happy path (4xx / 5xx
 * propagate as rejected promises); `item` echoes the rotated slug. */
export interface RotateNavCredentialResponse {
  ok: true;
  item: string;
}

/** PR-53 / session-73 — POST a single-slot NAV-credential rotation to
 * the backend. */
export async function rotateNavCredential(
  body: RotateNavCredentialRequest,
): Promise<RotateNavCredentialResponse> {
  return invoke<RotateNavCredentialResponse>("rotate_nav_credential", { body });
}

/** PR-54 / session-74 — closed-vocab discriminator on a partner row.
 * PascalCase wire mirror of `aberp::partners::PartnerKind`. Pinned by
 * `partner_kind_serde_round_trip_pin` on the Rust side; the SPA's
 * TS-strict consumption catches a backend drift at `npm run check`. */
export type PartnerKind = "Customer" | "Supplier" | "Both";

/** S428 — closed-vocab customer segment driving the margin profile.
 * Mirrors `aberp::partners::CustomerType`'s db-strings; `"unset"` is the
 * back-compat default. */
export type CustomerType =
  | "industrial"
  | "defense"
  | "aerospace"
  | "research"
  | "prototype_shop"
  | "oem"
  | "consumer"
  | "unset";

/** PR-54 / session-74 — single partner row. Snake_case JSON shape
 * mirrors `aberp::partners::Partner`'s `#[derive(Serialize)]` (no
 * `rename_all` directive on the Rust struct). `eu_vat_number` and the
 * address / bank / contact fields are all nullable since the operator
 * may skip them at create time. `deleted_at` is non-null only for soft-
 * deleted rows; the list endpoint hides them by default per A182. */
export interface Partner {
  /** Prefixed-ULID `prt_<26-char-ULID>`. */
  id: string;
  display_name: string;
  legal_name: string;
  kind: PartnerKind;
  /** PR-97 / ADR-0048 — closed-vocab buyer-kind discriminator.
   * Pre-PR-97 rows backfill to `"Domestic"` via the migration's
   * `DEFAULT 'Domestic'`. Drives whether `tax_number` is required
   * (`Domestic`) or forbidden (`PrivatePerson`) at the partner-form
   * validation gate. `Other` is named in the closed vocab but
   * v1-deferred per ADR-0048 §7. */
  customer_vat_status: CustomerVatStatusBody;
  /** S428 — closed-vocab customer segment driving the margin profile. */
  customer_type: CustomerType;
  /** PR-97 / ADR-0048 — nullable for non-Domestic statuses. */
  tax_number: string | null;
  eu_vat_number: string | null;
  address_street: string | null;
  address_postal_code: string | null;
  address_city: string | null;
  address_country: string | null;
  bank_account: string | null;
  contact_email: string | null;
  contact_phone: string | null;
  created_at: string;
  updated_at: string;
  deleted_at: string | null;
}

/** PR-54 / session-74 — request-body shape for `POST /api/partners` +
 * `PUT /api/partners/:id`. Mirror of `aberp::partners::PartnerInputs`
 * — every optional field defaults to `null` on the wire so the
 * backend's `#[serde(default)]` accepts the body without rejecting
 * missing keys. `display_name`, `legal_name`, `kind`, and `tax_number`
 * are required (the backend's `validate_partner_inputs` enforces). */
export interface PartnerInputs {
  display_name: string;
  legal_name: string;
  kind: PartnerKind;
  /** PR-97 / ADR-0048 — closed-vocab buyer-kind discriminator. The
   * form's three-option radio binds to this field; backend serde
   * defaults to `"Domestic"` when absent for pre-PR-97 callers. */
  customer_vat_status: CustomerVatStatusBody;
  /** S428 — closed-vocab customer segment driving the margin profile. */
  customer_type: CustomerType;
  /** PR-97 / ADR-0048 — nullable for non-Domestic statuses. */
  tax_number: string | null;
  eu_vat_number: string | null;
  address_street: string | null;
  address_postal_code: string | null;
  address_city: string | null;
  address_country: string | null;
  bank_account: string | null;
  contact_email: string | null;
  contact_phone: string | null;
}

/** PR-54 / session-74 — typed 400 validation body per field. Same
 * envelope shape as `SetupSellerInfoFieldError` (A157 inline-error
 * rendering pattern). */
export interface PartnerFieldError {
  field: string;
  message: string;
}

/** PR-54 / session-74 — typed 400 body for partner create / update.
 * Same discriminant as the seller-info path; consumed by the
 * PartnerForm modal's catch arm to surface per-field inline errors. */
export interface PartnerValidationErrorBody {
  error: "validation_failed";
  fields: PartnerFieldError[];
}

/** PR-54 / session-74 — `GET /api/partners[?search=]`. Used both by
 * the PartnersList screen (no search → full list) and by the typeahead
 * (search prefix, debounced 200ms). The backend filters case-
 * insensitively on `display_name` OR `legal_name` per
 * `aberp::partners::list_partners`. */
export async function listPartners(search?: string): Promise<Partner[]> {
  const trimmed = search?.trim();
  const args = trimmed && trimmed.length > 0 ? { search: trimmed } : {};
  return invoke<Partner[]>("list_partners", args);
}

/** PR-54 / session-74 — `GET /api/partners/:id`. */
export async function getPartner(partnerId: string): Promise<Partner> {
  return invoke<Partner>("get_partner", { partnerId });
}

/** PR-54 / session-74 — `POST /api/partners`. */
export async function createPartner(body: PartnerInputs): Promise<Partner> {
  return invoke<Partner>("create_partner", { body });
}

/** PR-54 / session-74 — `PUT /api/partners/:id`. */
export async function updatePartner(
  partnerId: string,
  body: PartnerInputs,
): Promise<Partner> {
  return invoke<Partner>("update_partner", { partnerId, body });
}

/** PR-54 / session-74 — `DELETE /api/partners/:id`. Soft-delete; the
 * row stays in the DB for historical-invoice resolution per A182. */
export async function deletePartner(partnerId: string): Promise<void> {
  await invoke<void>("delete_partner", { partnerId });
}

// ── S427 — Master Data → Machines CRUD ───────────────────────────────

/** S427 — closed-vocab machine family. PascalCase-free db-strings that
 * mirror `aberp::machines::MachineFamily`'s serde rename (no
 * `rename_all`; each variant carries an explicit kebab/abbrev rename).
 * The SPA's TS-strict consumption catches a backend drift at
 * `npm run check`. */
export type MachineFamily =
  | "3-axis-mill"
  | "5-axis-mill"
  | "wire-EDM"
  | "sinker-EDM"
  | "lathe"
  | "grinder"
  | "additive"
  | "other"
  // S4 / ADR-0094 Gap 2 — turn-mill family extension (mirrors the S3 enum).
  | "swiss-turn-mill"
  | "turn-mill"
  | "4-axis-mill";

/** S427 — single quoting-machine row. Snake_case JSON mirrors
 * `aberp::machines::QuotingMachine`'s `#[derive(Serialize)]`. The
 * envelope is a fixed `[x, y, z]` triple in millimetres.
 * `archived_at` is non-null only for soft-deleted rows; the list
 * endpoint hides them by default. */
export interface QuotingMachine {
  /** Prefixed-ULID `qcm_<26-char-ULID>`. */
  id: string;
  name: string;
  family: MachineFamily;
  max_envelope_xyz_mm: [number, number, number];
  daily_hours_avail: number;
  buffer_pct: number;
  enabled: boolean;
  created_at: string;
  updated_at: string;
  archived_at: string | null;
}

/** S427 — request body for `POST /api/machines` + `PUT
 * /api/machines/:id`. Mirror of `aberp::machines::MachineInputs`.
 * Backend defaults when omitted: `daily_hours_avail=16`,
 * `buffer_pct=20`, `enabled=true`. */
export interface MachineInputs {
  name: string;
  family: MachineFamily;
  max_envelope_xyz_mm: [number, number, number];
  daily_hours_avail: number;
  buffer_pct: number;
  enabled: boolean;
}

/** S427 — `GET /api/machines`. Full list of active (non-archived)
 * machines. */
export async function listMachines(): Promise<QuotingMachine[]> {
  return invoke<QuotingMachine[]>("list_machines");
}

/** S427 — `GET /api/machines/:id`. */
export async function getMachine(machineId: string): Promise<QuotingMachine> {
  return invoke<QuotingMachine>("get_machine", { machineId });
}

/** S427 — `POST /api/machines`. */
export async function createMachine(
  body: MachineInputs,
): Promise<QuotingMachine> {
  return invoke<QuotingMachine>("create_machine", { body });
}

/** S427 — `PUT /api/machines/:id`. */
export async function updateMachine(
  machineId: string,
  body: MachineInputs,
): Promise<QuotingMachine> {
  return invoke<QuotingMachine>("update_machine", { machineId, body });
}

/** S427 — `DELETE /api/machines/:id`. Soft-delete (archive); the row
 * stays in the DB. */
export async function archiveMachine(machineId: string): Promise<void> {
  await invoke<void>("archive_machine", { machineId });
}

/** S427 — `PUT /api/quote-pricing-jobs/:quote_id/lead-time-override`.
 * Set or clear the operator's lead-time override. `overrideDays`
 * null clears the override (effective lead-time falls back to the
 * engine-computed value). */
export async function overrideQuoteLeadTime(
  quoteId: string,
  overrideDays: number | null,
): Promise<void> {
  await invoke<void>("override_quote_lead_time", {
    quoteId,
    body: { override_days: overrideDays },
  });
}

// ── S428 — margin profiles master data + per-quote margin controls ───

/** S428 — one margin-profile row. Mirrors `aberp::margin_profiles::
 * MarginProfile`'s `#[derive(Serialize)]`. Percentages are wire fractions
 * (0.35 = 35%). */
export interface MarginProfile {
  /** `mp_<26-char-ULID>`. */
  id: string;
  name: string;
  customer_type: CustomerType;
  gross_margin_pct: number;
  min_margin_pct: number;
  notes: string | null;
  enabled: boolean;
  created_at: string;
  updated_at: string;
  archived_at: string | null;
}

/** S428 — request body for create/update. Mirrors
 * `aberp::margin_profiles::MarginProfileInputs`. */
export interface MarginProfileInputs {
  name: string;
  customer_type: CustomerType;
  gross_margin_pct: number;
  min_margin_pct: number;
  notes: string | null;
  enabled: boolean;
}

/** S428 — `GET /api/margin-profiles` (active rows). */
export async function listMarginProfiles(): Promise<MarginProfile[]> {
  return invoke<MarginProfile[]>("list_margin_profiles");
}

/** S428 — `GET /api/margin-profiles/:id`. */
export async function getMarginProfile(
  profileId: string,
): Promise<MarginProfile> {
  return invoke<MarginProfile>("get_margin_profile", { profileId });
}

/** S428 — `POST /api/margin-profiles`. */
export async function createMarginProfile(
  body: MarginProfileInputs,
): Promise<MarginProfile> {
  return invoke<MarginProfile>("create_margin_profile", { body });
}

/** S428 — `PUT /api/margin-profiles/:id`. */
export async function updateMarginProfile(
  profileId: string,
  body: MarginProfileInputs,
): Promise<MarginProfile> {
  return invoke<MarginProfile>("update_margin_profile", { profileId, body });
}

/** S428 — `DELETE /api/margin-profiles/:id`. Soft-delete (archive). */
export async function archiveMarginProfile(profileId: string): Promise<void> {
  await invoke<void>("archive_margin_profile", { profileId });
}

/** S428 — `POST /api/quote-pricing-jobs/:quote_id/buyer-partner`. Assign
 * (or clear, `partnerId: null`) the buyer partner; re-prices the job. */
export async function setQuoteBuyerPartner(
  quoteId: string,
  partnerId: string | null,
): Promise<void> {
  await invoke<unknown>("set_quote_buyer_partner", {
    quoteId,
    body: { partner_id: partnerId },
  });
}

/** S428 — `POST /api/quote-pricing-jobs/:quote_id/margin-override`. Set or
 * clear (`marginPct: null`) the operator override; re-prices. A below-floor
 * override needs `confirmBelowFloor: true` + a `reason`; otherwise the call
 * rejects with a `below_margin_floor` 409 (the caller shows the modal). */
export async function overrideQuoteMargin(
  quoteId: string,
  marginPct: number | null,
  confirmBelowFloor = false,
  reason: string | null = null,
): Promise<void> {
  await invoke<unknown>("override_quote_margin", {
    quoteId,
    body: {
      margin_pct: marginPct,
      confirm_below_floor: confirmBelowFloor,
      reason,
    },
  });
}

/** S2 / ADR-0094 Gap 1 — `POST /api/quote-pricing-jobs/:quote_id/stock-form`.
 * Set (or clear, with `kind: null`) the operator stock-form override and
 * re-price the job in place. Round bar uses (`od_mm` = diameter, `length_mm`);
 * tube uses (`od_mm`, `id_mm`, `length_mm`); `kind: null` reverts to the
 * inert rectangular-block default. Resolves with the corrected price. */
export interface StockFormResult {
  ok: boolean;
  stock_form: string | null;
  total_price_eur: number;
  below_floor: boolean;
}

export async function setQuoteStockForm(
  quoteId: string,
  body: {
    kind: "round_bar" | "tube" | null;
    od_mm: number | null;
    id_mm: number | null;
    length_mm: number | null;
  },
): Promise<StockFormResult> {
  return await invoke<StockFormResult>("set_quote_stock_form", { quoteId, body });
}

/** S6 / ADR-0094 Gap 3 — closed-vocab gear kind (mirrors
 * `aberp_quote_engine::GearKind::as_db_str`). */
export type GearKindDb = "external_spur_helical" | "internal_ring";

/** S6 — closed-vocab gear process (mirrors
 * `aberp_quote_engine::GearProcess::as_db_str`); includes `auto`. */
export type GearProcessDb =
  | "auto"
  | "hob"
  | "power_skive"
  | "shape"
  | "broach"
  | "wire_edm";

/** S6 — the concrete (rateable) processes only — `auto` is a per-op
 * directive, never a catalogue row. */
export type GearProcessConcrete = Exclude<GearProcessDb, "auto">;

/** S6 — one operator gear op (the engine `GearOp` wire shape). */
export interface GearOp {
  kind: GearKindDb;
  module_mm: number;
  teeth: number;
  face_width_mm: number;
  quality_agma: number;
  process: GearProcessDb;
}

/** S6 — `POST /…/gear-ops` result: the in-place re-price outcome. */
export interface GearOpsResult {
  ok: boolean;
  gear_count: number;
  total_price_eur: number | null;
  below_floor: boolean;
  repriced: boolean;
}

/** S6 — set/clear the operator gear ops for a quote and re-price in place.
 * An empty `gears` array clears the override back to the inert no-gear
 * default. Resolves with the corrected price. */
export async function setQuoteGearOps(
  quoteId: string,
  gears: GearOp[],
): Promise<GearOpsResult> {
  return await invoke<GearOpsResult>("set_quote_gear_ops", {
    quoteId,
    body: { gears },
  });
}

// ── S431 — Approved Vendor List (AVL) ────────────────────────────────

/** S431 — AVL approval lifecycle status. Mirrors
 * `aberp_compliance::avl::ApprovedStatus` storage tokens. */
export type ApprovedStatus =
  | "pending"
  | "approved"
  | "conditional"
  | "suspended"
  | "revoked";

/** S431 — AVL approval category (multi-select). Mirrors
 * `aberp_compliance::avl::ApprovalCategory` storage tokens. */
export type ApprovalCategory =
  | "general"
  | "itar"
  | "ear99"
  | "aerospace"
  | "defense"
  | "nuclear";

/** S431 — "Screen vendor" result. Mirrors
 * `aberp_compliance::avl::AvlScreeningResult` storage tokens. */
export type AvlScreeningResult =
  | "pass"
  | "conditional"
  | "fail"
  | "skipped_no_integration";

/** S431 — one AVL vendor row. Mirrors `aberp::avl_vendors::AvlVendor`'s
 * `#[derive(Serialize)]`. */
export interface AvlVendor {
  /** `avl_<26-char-ULID>`. */
  id: string;
  partner_id: string;
  approved_status: ApprovedStatus;
  approval_categories: ApprovalCategory[];
  approved_until_utc: string | null;
  screening_notes: string;
  reviewer_login: string;
  reviewed_at_utc: string | null;
  revoked_reason: string | null;
  created_at: string;
  updated_at: string;
}

/** S431 — request body for create (`POST /api/avl-vendors`). */
export interface VendorInputs {
  partner_id: string;
  approved_status: ApprovedStatus;
  approval_categories: ApprovalCategory[];
  approved_until_utc: string | null;
  screening_notes: string;
}

/** S431 — request body for edit (`PUT /api/avl-vendors/:id`). */
export interface VendorEditInputs {
  approval_categories: ApprovalCategory[];
  approved_until_utc: string | null;
  screening_notes: string;
}

/** S431 — `GET /api/avl-vendors`. */
export async function listAvlVendors(): Promise<AvlVendor[]> {
  return invoke<AvlVendor[]>("list_avl_vendors");
}

/** S431 — `GET /api/avl-vendors/:id`. */
export async function getAvlVendor(vendorId: string): Promise<AvlVendor> {
  return invoke<AvlVendor>("get_avl_vendor", { vendorId });
}

/** S431 — `POST /api/avl-vendors`. */
export async function createAvlVendor(body: VendorInputs): Promise<AvlVendor> {
  return invoke<AvlVendor>("create_avl_vendor", { body });
}

/** S431 — `PUT /api/avl-vendors/:id`. */
export async function updateAvlVendor(
  vendorId: string,
  body: VendorEditInputs,
): Promise<AvlVendor> {
  return invoke<AvlVendor>("update_avl_vendor", { vendorId, body });
}

/** S431 — `POST /api/avl-vendors/:id/status`. Change status; `force: true`
 * is the manual override (e.g. reactivating a revoked vendor). `reason` is
 * required when `newStatus === "revoked"`. */
export async function setAvlVendorStatus(
  vendorId: string,
  newStatus: ApprovedStatus,
  reason: string | null = null,
  force = false,
): Promise<AvlVendor> {
  return invoke<AvlVendor>("set_avl_vendor_status", {
    vendorId,
    body: { new_status: newStatus, reason, force },
  });
}

/** S431 — `POST /api/avl-vendors/:id/screen`. Records a (mock) screening +
 * fires `supplier.export_screened`. */
export async function screenAvlVendor(
  vendorId: string,
  categoriesScreened: ApprovalCategory[],
  screeningResult: AvlScreeningResult,
): Promise<AvlVendor> {
  return invoke<AvlVendor>("screen_avl_vendor", {
    vendorId,
    body: {
      categories_screened: categoriesScreened,
      screening_result: screeningResult,
    },
  });
}

/** S431 — `POST /api/avl-po-check`. The refuse-at-point-of-use PO gate; a
 * suspended/revoked vendor rejects (409). */
export async function avlPoCheck(partnerId: string): Promise<void> {
  await invoke<unknown>("avl_po_check", { body: { partner_id: partnerId } });
}

// ── S257 / PR-246 — Settings → Adapters CRUD ─────────────────────────

/** Closed-vocab MES adapter kinds. Wire strings match each adapter's
 * `Adapter::kind()` + the Rust `AdapterKind` serde rename. A SPA build
 * older than the backend may see an unknown kind string in a list row —
 * the Adapters page skips such rows gracefully (logs a console warning)
 * rather than crashing. */
export type AdapterKind =
  | "barcode-scanner"
  | "label-printer"
  | "cnc-machine"
  | "robot"
  | "laser-cutter";

// `AdapterStatus` (the closed-vocab live status vocab) is already
// defined below for the Workshop dashboard — reused here verbatim.

/** One adapter row from `GET /api/adapters` — persisted config joined
 * with live registry health. `device_name` is MTConnect-only; `model`
 * is UR-RTDE-only. */
export interface AdapterListItem {
  adapter_id: string;
  kind: AdapterKind;
  friendly_name: string;
  host: string;
  port: number;
  status: AdapterStatus;
  device_name?: string | null;
  model?: string | null;
}

/** Body for `POST /api/adapters`. The `adapter_id` is server-minted —
 * the operator supplies kind + friendly name + endpoint only. */
export interface AddAdapterInput {
  kind: AdapterKind;
  friendly_name: string;
  host: string;
  port: number;
  device_name?: string | null;
  model?: string | null;
}

/** Body for `PUT /api/adapters/:id`. `kind` + `adapter_id` are
 * immutable (changing the kind is a delete-then-add). */
export interface EditAdapterInput {
  friendly_name: string;
  host: string;
  port: number;
  device_name?: string | null;
  model?: string | null;
}

/** The full durable config the backend echoes on create/update. */
export interface AdapterConfigEntry {
  kind: AdapterKind;
  adapter_id: string;
  friendly_name: string;
  host: string;
  port: number;
  device_name?: string | null;
  model?: string | null;
}

/** S257 / PR-246 — `GET /api/adapters`. */
export async function listAdapters(): Promise<AdapterListItem[]> {
  const res = await invoke<{ adapters: AdapterListItem[] }>("list_adapters");
  return res.adapters;
}

/** S257 / PR-246 — `POST /api/adapters`. Adapter starts immediately. */
export async function createAdapter(
  body: AddAdapterInput,
): Promise<AdapterConfigEntry> {
  return invoke<AdapterConfigEntry>("create_adapter", { body });
}

/** S257 / PR-246 — `PUT /api/adapters/:id`. Hot restart in place. */
export async function updateAdapter(
  adapterId: string,
  body: EditAdapterInput,
): Promise<AdapterConfigEntry> {
  return invoke<AdapterConfigEntry>("update_adapter", { adapterId, body });
}

/** S257 / PR-246 — `DELETE /api/adapters/:id`. Stops + deregisters. */
export async function deleteAdapter(adapterId: string): Promise<void> {
  await invoke<void>("delete_adapter", { adapterId });
}

// ── S266 / PR-255 — Material Catalogue (auto-quoting strand) ──────────

/** Closed-vocab sourcing status. Mirrors the Rust `StockStatus`
 * (snake_case wire). Kept in sync with `STOCK_STATUS_ORDER` in
 * `material-catalogue.ts`. */
export type StockStatus =
  | "in_stock"
  | "source_1_2d"
  | "source_3_7d"
  | "special_order";

/** A persisted `quoting_materials` row, as returned by the backend. */
export interface QuotingMaterial {
  grade: string;
  display_name: string;
  density_g_cm3: number;
  cost_per_kg_eur: number;
  machining_difficulty: number;
  carbide_life_multiplier: number;
  stock_status: StockStatus;
  lead_time_default_days: number;
  quote_multiplier: number;
  notes: string | null;
  updated_at: string;
  updated_by_actor: string;
}

/** Operator-supplied create/update body (no audit fields). */
export interface QuotingMaterialInput {
  grade: string;
  display_name: string;
  density_g_cm3: number;
  cost_per_kg_eur: number;
  machining_difficulty: number;
  carbide_life_multiplier: number;
  stock_status: StockStatus;
  lead_time_default_days: number;
  quote_multiplier: number;
  notes: string | null;
}

/** Storefront catalogue-push status, surfaced as the "last push" /
 * re-paste-bearer banner. */
export interface CataloguePushStatus {
  running: boolean;
  paused: boolean;
  last_attempt_at: string | null;
  last_outcome: string | null;
  last_pushed_count: number | null;
  last_detail: string | null;
}

export interface MaterialCatalogueListResult {
  materials: QuotingMaterial[];
  push_status: CataloguePushStatus;
}

/** S266 / PR-255 — `GET /api/quoting-materials`. */
export async function listQuotingMaterials(): Promise<MaterialCatalogueListResult> {
  return invoke<MaterialCatalogueListResult>("list_quoting_materials");
}

/** S266 / PR-255 — `POST /api/quoting-materials`. */
export async function createQuotingMaterial(
  body: QuotingMaterialInput,
): Promise<QuotingMaterial> {
  return invoke<QuotingMaterial>("create_quoting_material", { body });
}

/** S266 / PR-255 — `PUT /api/quoting-materials/:grade`. */
export async function updateQuotingMaterial(
  grade: string,
  body: QuotingMaterialInput,
): Promise<QuotingMaterial> {
  return invoke<QuotingMaterial>("update_quoting_material", { grade, body });
}

/** S266 / PR-255 — `DELETE /api/quoting-materials/:grade`. */
export async function deleteQuotingMaterial(grade: string): Promise<void> {
  await invoke<void>("delete_quoting_material", { grade });
}

/** S289 / PR-270 — `POST /api/quoting-materials/test-push`. Outcome
 * envelope returned to the Settings → Material Catalogue "Test
 * catalogue push" button. */
export interface CataloguePushTestOutcome {
  outcome: "succeeded" | "failed";
  error_class?: "auth" | "transport" | "storage" | "dormant";
  error_detail?: string;
  pushed_count?: number;
}

/** S289 / PR-270 — operator-clicked probe of the storefront catalogue
 * endpoint. Uses the current storefront credential snapshot (same one
 * the daemon reads); no body needed. */
export async function testCataloguePush(): Promise<CataloguePushTestOutcome> {
  return invoke<CataloguePushTestOutcome>("test_catalogue_push");
}

// ── S267 / PR-256 — quoting tunables types + endpoints ─────────────

/** Closed-vocab feature type. Mirror of the Rust `FeatureType` enum. */
export type FeatureType =
  | "pocket"
  | "hole"
  | "slot"
  | "thread"
  | "undercut_5axis"
  | "thin_wall"
  | "surface"
  | "engraving";

export const FEATURE_TYPES: readonly FeatureType[] = [
  "pocket",
  "hole",
  "slot",
  "thread",
  "undercut_5axis",
  "thin_wall",
  "surface",
  "engraving",
] as const;

/** Closed-vocab size bucket. Boundaries are hardcoded in
 * `quoting_tunables::SizeBucket::range_mm` (v1 isn't tunable; see
 * module docs). */
export type SizeBucket = "XS" | "S" | "M" | "L" | "XL";
export const SIZE_BUCKETS: readonly SizeBucket[] = ["XS", "S", "M", "L", "XL"] as const;

/** Closed-vocab tolerance range. */
export type ToleranceRange =
  | "loose"
  | "standard"
  | "tight"
  | "precision"
  | "ultra_precision";
export const TOLERANCE_RANGES: readonly ToleranceRange[] = [
  "loose",
  "standard",
  "tight",
  "precision",
  "ultra_precision",
] as const;

export interface ComplexityRule {
  // S410 / [[no-sql-specific]] — app-minted prefixed ULID (`qcr_…`),
  // not a DB-sequence integer.
  id: string;
  feature_type: FeatureType;
  size_bucket: SizeBucket;
  count_min: number;
  count_max: number | null;
  base_time_minutes: number;
  multiplier: number;
  setup_penalty_minutes: number;
  notes: string | null;
  updated_at: string;
  updated_by_actor: string;
}

export interface ComplexityRuleInput {
  feature_type: FeatureType;
  size_bucket: SizeBucket;
  count_min: number;
  count_max: number | null;
  base_time_minutes: number;
  multiplier: number;
  setup_penalty_minutes: number;
  notes: string | null;
}

export interface ToleranceMultiplier {
  tolerance_range: ToleranceRange;
  multiplier: number;
  inspection_minutes_per_feature: number;
  notes: string | null;
  updated_at: string;
  updated_by_actor: string;
}

export interface ToleranceMultiplierInput {
  tolerance_range: ToleranceRange;
  multiplier: number;
  inspection_minutes_per_feature: number;
  notes: string | null;
}

export interface QuotingParameters {
  scrap_factor: number;
  profit_margin_base: number;
  overhead_factor: number;
  setup_amortization_threshold: number;
  min_margin: number;
  exotic_material_tax: number;
  // S418 geometry-model knobs (report §8.1).
  machining_rate_eur_per_minute: number;
  cad_cam_rate_eur_per_hour: number;
  cad_cam_base_hours: number;
  mrr_rough_ref_cm3_per_min: number;
  t_finish_min_per_cm2: number;
  setup_base_min: number;
  setup_5axis_min: number;
  // S4 / ADR-0094 Gap 2 — bar-feeder capacity (mm) for engine routing.
  bar_capacity_mm: number;
  notes: string | null;
  updated_at: string;
  updated_by_actor: string;
}

export interface QuotingParametersInput {
  scrap_factor: number;
  profit_margin_base: number;
  overhead_factor: number;
  setup_amortization_threshold: number;
  min_margin: number;
  exotic_material_tax: number;
  // S418 geometry-model knobs (report §8.1).
  machining_rate_eur_per_minute: number;
  cad_cam_rate_eur_per_hour: number;
  cad_cam_base_hours: number;
  mrr_rough_ref_cm3_per_min: number;
  t_finish_min_per_cm2: number;
  setup_base_min: number;
  setup_5axis_min: number;
  // S4 / ADR-0094 Gap 2 — bar-feeder capacity (mm) for engine routing.
  bar_capacity_mm: number;
  notes: string | null;
}

export interface StockAdjustment {
  // S410 / [[no-sql-specific]] — app-minted prefixed ULID (`qsa_…`),
  // not a DB-sequence integer.
  id: string;
  grade: string;
  stock_status: StockStatus;
  price_adjustment_pct: number;
  notes: string | null;
  updated_at: string;
  updated_by_actor: string;
}

export interface StockAdjustmentInput {
  grade: string;
  stock_status: StockStatus;
  price_adjustment_pct: number;
  notes: string | null;
}

export async function listComplexityRules(): Promise<{ rules: ComplexityRule[] }> {
  return invoke<{ rules: ComplexityRule[] }>("list_complexity_rules");
}
export async function createComplexityRule(
  body: ComplexityRuleInput,
): Promise<ComplexityRule> {
  return invoke<ComplexityRule>("create_complexity_rule", { body });
}
export async function updateComplexityRule(
  id: string,
  body: ComplexityRuleInput,
): Promise<ComplexityRule> {
  return invoke<ComplexityRule>("update_complexity_rule", { id, body });
}
export async function deleteComplexityRule(id: string): Promise<void> {
  await invoke<void>("delete_complexity_rule", { id });
}

export async function listToleranceMultipliers(): Promise<{
  multipliers: ToleranceMultiplier[];
}> {
  return invoke<{ multipliers: ToleranceMultiplier[] }>("list_tolerance_multipliers");
}
export async function updateToleranceMultiplier(
  range: ToleranceRange,
  body: ToleranceMultiplierInput,
): Promise<ToleranceMultiplier> {
  return invoke<ToleranceMultiplier>("update_tolerance_multiplier", { range, body });
}

export async function getQuotingParameters(): Promise<QuotingParameters> {
  return invoke<QuotingParameters>("get_quoting_parameters");
}
export async function updateQuotingParameters(
  body: QuotingParametersInput,
): Promise<QuotingParameters> {
  return invoke<QuotingParameters>("update_quoting_parameters", { body });
}

export async function listStockAdjustments(): Promise<{
  adjustments: StockAdjustment[];
}> {
  return invoke<{ adjustments: StockAdjustment[] }>("list_stock_adjustments");
}
export async function createStockAdjustment(
  body: StockAdjustmentInput,
): Promise<StockAdjustment> {
  return invoke<StockAdjustment>("create_stock_adjustment", { body });
}
export async function updateStockAdjustment(
  id: string,
  body: StockAdjustmentInput,
): Promise<StockAdjustment> {
  return invoke<StockAdjustment>("update_stock_adjustment", { id, body });
}
export async function deleteStockAdjustment(id: string): Promise<void> {
  await invoke<void>("delete_stock_adjustment", { id });
}

// ── S4 / ADR-0094 Gap 2 — Master Data → Machine Rates CRUD ───────────

/** S4 — a `quoting_machine_rates` row (family-keyed EUR/min). Mirrors
 * `aberp::quoting_machine_rates::MachineRateRow`'s `#[derive(Serialize)]`.
 * One row per family per tenant. */
export interface MachineRate {
  /** Prefixed-ULID `qmr_<26-char-ULID>`. */
  id: string;
  family: MachineFamily;
  attended_rate_eur_per_min: number;
  lights_out_factor: number;
  unattended_capable: boolean;
  notes: string | null;
  updated_at: string;
  updated_by_actor: string;
}

/** S4 — request body for create/update. Mirror of
 * `aberp::quoting_machine_rates::MachineRateInputs`. */
export interface MachineRateInput {
  family: MachineFamily;
  attended_rate_eur_per_min: number;
  lights_out_factor: number;
  unattended_capable: boolean;
  notes: string | null;
}

export async function listMachineRates(): Promise<{ rates: MachineRate[] }> {
  return invoke<{ rates: MachineRate[] }>("list_machine_rates");
}
export async function createMachineRate(
  body: MachineRateInput,
): Promise<MachineRate> {
  return invoke<MachineRate>("create_machine_rate", { body });
}
export async function updateMachineRate(
  id: string,
  body: MachineRateInput,
): Promise<MachineRate> {
  return invoke<MachineRate>("update_machine_rate", { id, body });
}
export async function deleteMachineRate(id: string): Promise<void> {
  await invoke<void>("delete_machine_rate", { id });
}

// ── ADR-0112 Part C (D-19 C2) — quoting_drilling_rates catalogue ─────

/** A `quoting_drilling_rates` row (material-group-keyed drilling cycle-time
 * coefficients). Mirrors `aberp::quoting_drilling_rates::DrillingRateRow`'s
 * `#[derive(Serialize)]`. One row per material group per tenant. A row with
 * `feed_mm_per_min_per_mm_dia === 0` is INERT — the engine prices no drilling
 * for that material until a real feed is set. Defense-only: on a Portable
 * build the CRUD commands reject (403). */
export interface DrillingRate {
  /** Prefixed-ULID `qdr_<26-char-ULID>`. */
  id: string;
  material_group: string;
  /** Cutting feed, mm/min per mm of drill diameter. `0` ⇒ inert. */
  feed_mm_per_min_per_mm_dia: number;
  peck_depth_dia_multiple: number;
  peck_retract_sec: number;
  rapid_per_hole_sec: number;
  tool_change_sec: number;
  flat_bottom_factor: number;
  unknown_end_condition_factor: number;
  notes: string | null;
  updated_at: string;
  updated_by_actor: string;
}

/** Request body for create/update. Mirror of
 * `aberp::quoting_drilling_rates::DrillingRateInputs`. */
export interface DrillingRateInput {
  material_group: string;
  feed_mm_per_min_per_mm_dia: number;
  peck_depth_dia_multiple: number;
  peck_retract_sec: number;
  rapid_per_hole_sec: number;
  tool_change_sec: number;
  flat_bottom_factor: number;
  unknown_end_condition_factor: number;
  notes: string | null;
}

export async function listDrillingRates(): Promise<{ rates: DrillingRate[] }> {
  return invoke<{ rates: DrillingRate[] }>("list_drilling_rates");
}
export async function createDrillingRate(
  body: DrillingRateInput,
): Promise<DrillingRate> {
  return invoke<DrillingRate>("create_drilling_rate", { body });
}
export async function updateDrillingRate(
  id: string,
  body: DrillingRateInput,
): Promise<DrillingRate> {
  return invoke<DrillingRate>("update_drilling_rate", { id, body });
}
export async function deleteDrillingRate(id: string): Promise<void> {
  await invoke<void>("delete_drilling_rate", { id });
}

// ── S6 / ADR-0094 Gap 3 — quoting_gear_processes catalogue ───────────

/** S6 — a `quoting_gear_processes` row (process-keyed time coefficients).
 * Mirrors `aberp::quoting_gear_processes::GearProcessRow`'s
 * `#[derive(Serialize)]`. One row per concrete process per tenant. */
export interface GearProcessRate {
  /** Prefixed-ULID `qgp_<26-char-ULID>`. */
  id: string;
  process: GearProcessConcrete;
  setup_min: number;
  min_per_tooth: number;
  module_exponent: number;
  agma_quality_factor_base: number;
  in_cycle_factor: number;
  notes: string | null;
  updated_at: string;
  updated_by_actor: string;
}

/** S6 — request body for create/update. Mirror of
 * `aberp::quoting_gear_processes::GearProcessInputs`. */
export interface GearProcessRateInput {
  process: GearProcessConcrete;
  setup_min: number;
  min_per_tooth: number;
  module_exponent: number;
  agma_quality_factor_base: number;
  in_cycle_factor: number;
  notes: string | null;
}

export async function listGearProcesses(): Promise<{
  processes: GearProcessRate[];
}> {
  return invoke<{ processes: GearProcessRate[] }>("list_gear_processes");
}
export async function createGearProcess(
  body: GearProcessRateInput,
): Promise<GearProcessRate> {
  return invoke<GearProcessRate>("create_gear_process", { body });
}
export async function updateGearProcess(
  id: string,
  body: GearProcessRateInput,
): Promise<GearProcessRate> {
  return invoke<GearProcessRate>("update_gear_process", { id, body });
}
export async function deleteGearProcess(id: string): Promise<void> {
  await invoke<void>("delete_gear_process", { id });
}

// ── T5 / ADR-0097 Part 2 — tolerance cost-rate catalogue CRUD ────────

/** T5 — a `quoting_tolerance_cost_rates` row (band-keyed cost drivers).
 * Mirrors `aberp::quoting_tolerance_cost_rates::ToleranceCostRateRow`'s
 * `#[derive(Serialize)]`. One row per ToleranceRange band per tenant. */
export interface ToleranceCostRate {
  /** Prefixed-ULID `qtcr_<26-char-ULID>`. */
  id: string;
  /** Governing band db-string (mirrors `ToleranceRange::as_db_str`). */
  tolerance_class: ToleranceRange;
  finish_passes_add: number;
  inproc_inspection_min: number;
  cmm_min_per_critical_feature: number;
  rework_scrap_pct: number;
  feed_slowdown_factor: number;
  grinding_escalation: boolean;
  notes: string | null;
  updated_at: string;
  updated_by_actor: string;
}

/** T5 — request body for create/update. Mirror of
 * `aberp::quoting_tolerance_cost_rates::ToleranceCostRateInputs`. */
export interface ToleranceCostRateInput {
  tolerance_class: ToleranceRange;
  finish_passes_add: number;
  inproc_inspection_min: number;
  cmm_min_per_critical_feature: number;
  rework_scrap_pct: number;
  feed_slowdown_factor: number;
  grinding_escalation: boolean;
  notes: string | null;
}

export async function listToleranceCostRates(): Promise<{
  rates: ToleranceCostRate[];
}> {
  return invoke<{ rates: ToleranceCostRate[] }>("list_tolerance_cost_rates");
}
export async function createToleranceCostRate(
  body: ToleranceCostRateInput,
): Promise<ToleranceCostRate> {
  return invoke<ToleranceCostRate>("create_tolerance_cost_rate", { body });
}
export async function updateToleranceCostRate(
  id: string,
  body: ToleranceCostRateInput,
): Promise<ToleranceCostRate> {
  return invoke<ToleranceCostRate>("update_tolerance_cost_rate", { id, body });
}
export async function deleteToleranceCostRate(id: string): Promise<void> {
  await invoke<void>("delete_tolerance_cost_rate", { id });
}

// ── T5 / ADR-0097 Part 2 — per-job tolerance editor (operator intake) ─

/** T5 — ISO 2768 general-tolerance class (mirrors
 * `aberp_quote_engine::GeneralClass::as_db_str`). */
export type GeneralClassDb =
  | "iso2768_fine"
  | "iso2768_medium"
  | "iso2768_coarse"
  | "iso2768_very_coarse";

/** T5 — the drawing-side tolerance specification. A serde-tagged union
 * mirroring `aberp_quote_engine::ToleranceSpec` (`tag = "kind"`, snake_case).
 * `unspecified` is the inert default (defers to the resolved target). */
export type ToleranceSpec =
  | { kind: "unspecified" }
  | { kind: "general_class"; class: GeneralClassDb }
  | { kind: "it_grade"; grade: number }
  | { kind: "plus_minus"; value_mm: number }
  | { kind: "per_drawing" };

/** T5 — a per-critical-feature tolerance callout (mirrors
 * `aberp_quote_engine::FeatureTolerance`). `feature_index` binds it to
 * `FeatureGraph.features[feature_index]`. */
export interface FeatureTolerance {
  feature_index: number;
  spec: ToleranceSpec;
}

/** T5 — request body for `POST /…/tolerance`: the part's overall spec + the
 * per-critical-feature callouts. An all-default body (overall `unspecified`,
 * no callouts) clears the override back to inert. */
export interface ToleranceBody {
  overall: ToleranceSpec;
  critical_features: FeatureTolerance[];
}

/** T5 — `POST /…/tolerance` result: the resolved band + in-place re-price. */
export interface ToleranceResult {
  ok: boolean;
  /** Resolved overall band db-string, or `null` when overall is unspecified
   * (only critical features tightened) or the override was cleared. */
  tolerance_class: ToleranceRange | null;
  /** `true` when a per-drawing (GD&T) spec needs manual review. */
  manual_review: boolean;
  total_price_eur: number | null;
  below_floor: boolean;
  repriced: boolean;
}

/** T5 — set/clear the operator's per-job tolerance and re-price in place. An
 * all-default body clears the override. Operator-only (full professional
 * taxonomy: class / IT grade / explicit ±). */
export async function setQuoteTolerance(
  quoteId: string,
  body: ToleranceBody,
): Promise<ToleranceResult> {
  return await invoke<ToleranceResult>("set_quote_tolerance", {
    quoteId,
    body,
  });
}

// ── S273 / PR-262 / ADR-0069 — material-side Inventory Balances ──────

/** S273 — one row of `inventory_balances`, plus a derived
 *  `available_qty = on_hand_qty - reserved_qty - committed_qty` the
 *  server computes for the SPA to render red-on-negative. v1: no
 *  reservation timeout, no reverse transitions; `qty` is QUOTE
 *  quantity (units, NOT kg) until the CAD-extract pipeline plumbs
 *  through volume → density → mass. */
export interface InventoryBalance {
  tenant_id: string;
  material_grade: string;
  on_hand_qty: number;
  reserved_qty: number;
  committed_qty: number;
  consumed_qty: number;
  available_qty: number;
  unit_of_measure: string;
  last_updated: string;
  // S432 — material-traceability heat-lot assignment. All four are
  // nullable: a balance row exists from its first DEAL upsert, but a
  // heat lot is only stamped once an operator assigns one.
  heat_lot_number: string | null;
  mill_test_report_url: string | null;
  heat_assigned_at_utc: string | null;
  heat_assigned_by_operator: string | null;
}

export interface InventoryBalancesResult {
  balances: InventoryBalance[];
}

/** S432 — response body of `POST /api/inventory-balances/:grade/heat-lot`.
 * Mirrors the backend `HeatLotAssignment`. */
export interface HeatLotAssignment {
  material_grade: string;
  heat_lot_number: string;
  mill_test_report_url: string | null;
  heat_assigned_at_utc: string;
  heat_assigned_by_operator: string;
}

/** S432 — one quote reference in a trace report. */
export interface TraceQuoteRef {
  quote_id: string;
  state: string;
}

/** S432 — one work-order reference in a trace report. */
export interface TraceWorkOrderRef {
  wo_id: string;
  wo_number: string;
  state: string;
  source_quote_id: string | null;
}

/** S432 — `GET /api/material-traceability` report. Chain-of-custody for a
 * material id or a heat lot: the balance row, the quotes/work-orders that
 * touched it, and an invoices placeholder (not tracked yet). */
export interface MaterialTraceReport {
  query_kind: "material_id" | "heat_lot";
  query_value: string;
  material_id: string | null;
  material: InventoryBalance | null;
  quotes: TraceQuoteRef[];
  work_orders: TraceWorkOrderRef[];
  invoices: string[];
  invoices_note: string;
}

/** S273 — `GET /api/inventory-balances`. Read-only list scoped to the
 *  operator's tenant. The DEAL saga writes through the server-side
 *  `commit_material_in_tx`; there is no SPA-driven write surface in
 *  v1 (a future Edit form would land here). */
export async function listInventoryBalances(): Promise<InventoryBalancesResult> {
  return invoke<InventoryBalancesResult>("list_inventory_balances");
}

/** S432 — `POST /api/inventory-balances/:grade/heat-lot`. Stamp (or
 * re-stamp) the heat lot + optional mill-test-report URL on a grade's
 * balance row. `millTestReportUrl` is `null` when the operator leaves it
 * blank. Backend 400 on an invalid lot/url, 404 when the grade has no
 * stock row. */
export async function assignHeatLot(
  grade: string,
  heatLotNumber: string,
  millTestReportUrl: string | null,
): Promise<HeatLotAssignment> {
  return invoke<HeatLotAssignment>("assign_heat_lot", {
    grade,
    heatLotNumber,
    millTestReportUrl,
  });
}

/** S432 — `GET /api/material-traceability?material_id=…|heat_lot=…`. The
 * operator-facing chain-of-custody lookup; pass exactly one of the two
 * keys (the other stays `null`). */
export async function materialTraceability(params: {
  materialId?: string;
  heatLot?: string;
}): Promise<MaterialTraceReport> {
  return invoke<MaterialTraceReport>("material_traceability", {
    materialId: params.materialId ?? null,
    heatLot: params.heatLot ?? null,
  });
}

// ── D-11 — material reservation FSM + certificate capture ────────────

/** D-11 — the material-reservation FSM states (serde snake_case). */
export type ReservationState =
  | "reserved"
  | "committed"
  | "consumed"
  | "released";

/** D-11 — outcome of reserve / release / consume. `previous_state` is
 * `null` on a fresh reserve; `balance_after` is the grade's balance row
 * as it stands after the transition committed. */
export interface MaterialReservationOutcome {
  reservation_id: string;
  quote_id: string;
  material_grade: string;
  qty: number;
  qty_unit_kind: "units" | "kg";
  previous_state: ReservationState | null;
  new_state: ReservationState;
  balance_after: InventoryBalance;
}

/** D-11 — the kind of material certificate on file (serde snake_case). */
export type MaterialCertKind = "mill_cert" | "cofa" | "heat_treatment";

/** D-11 — one row of `material_certificates`: a validated URL reference
 * (`https` / `http` / `file`), optionally bound to a lot. */
export interface MaterialCertRecord {
  cert_id: string;
  material_grade: string;
  cert_kind: MaterialCertKind;
  cert_url: string;
  lot_id: string | null;
  attached_at_utc: string;
  attached_by_operator: string;
}

/** D-11 — `GET /api/inventory-balances/:grade/certs` response. */
export interface MaterialCertsResult {
  certs: MaterialCertRecord[];
}

/** D-11 — `POST /api/inventory-balances/:grade/reserve`. Soft-earmark
 * `qty` of a grade against a quote (`quoteId` → `manual` when omitted).
 * `qtyUnitKind` defaults to `kg`. Backend 409 when the earmark would push
 * available stock negative. */
export async function reserveMaterial(
  grade: string,
  qty: number,
  opts?: { qtyUnitKind?: "units" | "kg"; quoteId?: string },
): Promise<MaterialReservationOutcome> {
  return invoke<MaterialReservationOutcome>("reserve_material", {
    grade,
    qty,
    qtyUnitKind: opts?.qtyUnitKind ?? null,
    quoteId: opts?.quoteId ?? null,
  });
}

/** D-11 — `POST /api/inventory-reservations/:id/release`. Return an
 * earmark to the pool with an optional reason. Backend 404 when the
 * reservation is unknown, 409 on an already-terminal reservation. */
export async function releaseReservation(
  reservationId: string,
  reason: string | null = null,
): Promise<MaterialReservationOutcome> {
  return invoke<MaterialReservationOutcome>("release_reservation", {
    reservationId,
    reason,
  });
}

/** D-11 — `POST /api/inventory-reservations/:id/consume`. Physically draw
 * a reserved earmark down out of stock. Backend 404 / 409 as for release. */
export async function consumeReservation(
  reservationId: string,
): Promise<MaterialReservationOutcome> {
  return invoke<MaterialReservationOutcome>("consume_reservation", {
    reservationId,
  });
}

/** D-11 — `POST /api/inventory-balances/:grade/certs`. File a material
 * certificate as a validated URL reference, optionally bound to a lot.
 * Backend 400 on an unknown kind or a bad URL. */
export async function attachMaterialCert(
  grade: string,
  certKind: MaterialCertKind,
  certUrl: string,
  lotId: string | null = null,
): Promise<MaterialCertRecord> {
  return invoke<MaterialCertRecord>("attach_material_cert", {
    grade,
    certKind,
    certUrl,
    lotId,
  });
}

/** D-11 — `GET /api/inventory-balances/:grade/certs`. The certificates
 * filed on a grade, newest first. */
export async function listMaterialCerts(
  grade: string,
): Promise<MaterialCertsResult> {
  return invoke<MaterialCertsResult>("list_material_certs", { grade });
}

// ── D-09 — DFARS 252.204-7012 cyber-incident intake ──────────────────

/** D-09 — incident severity (serde snake_case). */
export type IncidentSeverity =
  | "informational"
  | "low"
  | "medium"
  | "high"
  | "critical";

/** D-09 — how the incident was detected (serde snake_case). */
export type DetectionSource =
  | "siem"
  | "user_report"
  | "vendor_notification"
  | "audit"
  | "other";

/** D-09 — operator intake for `POST /api/cyber-incidents`. `operatorUserId`
 * is NOT sent — the server fills it from the session. `detectedAtMs` defaults
 * to server-now when omitted. */
export interface CyberIncidentInput {
  severity: IncidentSeverity;
  scopeDescription: string;
  detectionSource: DetectionSource;
  detectedAtMs?: number | null;
  cdiAffected?: boolean;
  cuiAffected?: boolean;
  ocsAffected?: boolean;
  exfiltrationSuspected?: boolean;
  affectedSystems?: string[];
  mitigationNotes?: string | null;
}

/** D-09 — the recorded incident. `dod_72h_report_due_at_ms` is present iff
 * CDI or OCS is affected (the DFARS 252.204-7012(c) clock). */
export interface CyberIncidentRecord {
  incident_id: string;
  detected_at_ms: number;
  operator_user_id: string;
  severity: IncidentSeverity;
  scope_description: string;
  cdi_affected: boolean;
  cui_affected: boolean;
  ocs_affected: boolean;
  exfiltration_suspected: boolean;
  affected_systems: string[];
  detection_source: DetectionSource;
  mitigation_notes: string | null;
  dod_72h_report_due_at_ms: number | null;
}

/** D-09 — `POST /api/cyber-incidents`. Declare a detected cyber incident; the
 * backend validates severity/detection source and computes the 72h deadline.
 * Backend 400 on an unknown severity/detection source or an empty scope. */
export async function recordCyberIncident(
  input: CyberIncidentInput,
): Promise<CyberIncidentRecord> {
  return invoke<CyberIncidentRecord>("record_cyber_incident", {
    severity: input.severity,
    scopeDescription: input.scopeDescription,
    detectionSource: input.detectionSource,
    detectedAtMs: input.detectedAtMs ?? null,
    cdiAffected: input.cdiAffected ?? false,
    cuiAffected: input.cuiAffected ?? false,
    ocsAffected: input.ocsAffected ?? false,
    exfiltrationSuspected: input.exfiltrationSuspected ?? false,
    affectedSystems: input.affectedSystems ?? [],
    mitigationNotes: input.mitigationNotes ?? null,
  });
}

// ── D-08 — CUI marking + access-event trail (on a product) ───────────

/** D-08 — classification band. `cui` requires a `category`; the others take
 * none. */
export type CuiBand =
  | "unclassified"
  | "cui"
  | "confidential"
  | "secret"
  | "top_secret";

/** D-08 — DoD CUI Registry category tokens (this build's starter subset). */
export type CuiCategory =
  | "cti"
  | "prvcy"
  | "expt"
  | "crit"
  | "lei"
  | "ifg"
  | "inf"
  | "isvi"
  | "proc"
  | "prop";

/** D-08 — limited-dissemination control tokens. */
export type CuiDissemination = "noforn" | "fedcon" | "nocon" | "dl_only";

/** D-08 — intake for `POST /api/products/:id/cui-marking`. */
export interface CuiMarkingInput {
  band: CuiBand;
  category?: CuiCategory | null;
  dissemination?: CuiDissemination[];
}

/** D-08 — the stored marking. `banner_str` is the authoritative rendered DoD
 * banner (e.g. `"CUI//SP-CTI//NOFORN"`). */
export interface CuiMarkingRecord {
  entity_kind: string;
  entity_id: string;
  band: CuiBand;
  category: string | null;
  dissemination: string[];
  banner_str: string;
  applied_by_operator: string;
  applied_at_utc: string;
}

/** D-08 — `POST /api/products/:id/cui-marking`. Apply a CUI/classification
 * marking; the backend validates + renders the banner. Backend 400 on a bad
 * band/category/dissemination, 404 when the product does not exist. */
export async function applyProductCuiMarking(
  productId: string,
  input: CuiMarkingInput,
): Promise<CuiMarkingRecord> {
  return invoke<CuiMarkingRecord>("apply_product_cui_marking", {
    productId,
    band: input.band,
    category: input.category ?? null,
    dissemination: input.dissemination ?? [],
  });
}

/** D-08 — `GET /api/products/:id/cui-marking`. The product's marking, or
 * `null` when unmarked. Reading a MARKED product records a CUI access GRANT
 * server-side. */
export async function getProductCuiMarking(
  productId: string,
): Promise<CuiMarkingRecord | null> {
  const res = await invoke<{ marking: CuiMarkingRecord | null }>(
    "get_product_cui_marking",
    { productId },
  );
  return res.marking;
}

// ── D-10 — DPAS priority-rating assignment ───────────────────────────

/** D-10 — outcome of assigning a supplier's DPAS rating. `dpas_rating` is the
 * canonical rendered form (e.g. `"DO-A1"`); `previous_rating` is what the
 * supplier carried before (null when first assigned). */
export interface DpasRatingOutcome {
  partner_id: string;
  dpas_rating: string;
  previous_rating: string | null;
}

/** D-10 — `POST /api/partners/:id/dpas-rating`. Assign the 15 CFR 700 DPAS
 * rating (`DO`/`DX` + program symbol, e.g. `"DO-A1"`) a supplier is approved
 * to service; the backend validates + renders it and fires
 * `supplier.dpas_priority_set`. Backend 400 on a malformed rating, 404 when the
 * partner does not exist. */
export async function setPartnerDpasRating(
  partnerId: string,
  dpasRating: string,
): Promise<DpasRatingOutcome> {
  return invoke<DpasRatingOutcome>("set_partner_dpas_rating", {
    partnerId,
    dpasRating,
  });
}

// ── D-15 — the 21 CFR Part 11 e-signature ceremony ───────────────────

/** D-15 — the completed signature ceremony. The signer id + algorithm +
 * timestamp are produced by the DigitalIdProvider server-side. */
export interface SignatureCeremonyRecord {
  operator_user_id: string;
  operator_display_name: string;
  signed_record_kind: string;
  signed_record_id: string;
  signature_algorithm: string;
  signed_at_ms: number;
}

/** D-15 — `POST /api/e-signature`. Apply an electronic signature to a record
 * (identified by a kind discriminator + id) under the operator's registered
 * digital identity. Backend 400 when the target kind/id is empty. */
export async function applySignature(
  signedRecordKind: string,
  signedRecordId: string,
): Promise<SignatureCeremonyRecord> {
  return invoke<SignatureCeremonyRecord>("apply_signature", {
    signedRecordKind,
    signedRecordId,
  });
}

/** S438 — one traced part with its production + customer chain resolved. */
export interface PartTraceRow {
  part_uid: string;
  serial_number: string;
  data_matrix_payload: string;
  heat_lot_reference: string | null;
  wo_id: string;
  wo_number: string;
  wo_state: string;
  source_quote_id: string | null;
  customer_partner_id: string | null;
  customer_name: string | null;
}

/** S438 — `GET /api/part-traceability` report. One row for a forward
 * (part_uid) trace, many for a reverse (customer_id) trace. */
export interface PartTraceReport {
  query_kind: "part_uid" | "customer";
  query_value: string;
  found: boolean;
  parts: PartTraceRow[];
}

/** S438 — `POST /api/work-orders/:id/mark-parts` response. */
export interface MarkPartsResponse {
  part_marks: PartMark[];
}

/** S438 — `POST /api/work-orders/:id/mark-parts`. One optional serial per
 * unit (blank → server auto-derives). Part UID + DataMatrix are minted
 * server-side. Backend 409 if the WO is not Completed / not defense-aero /
 * already marked. */
export async function markParts(
  woId: string,
  serials: string[],
): Promise<MarkPartsResponse> {
  return invoke<MarkPartsResponse>("mark_parts", {
    woId,
    body: { serials },
  });
}

/** S438 — `GET /api/part-traceability?part_uid=…|customer_id=…`. The Part
 * UID Lookup; pass exactly one of the two keys (the other stays `null`). */
export async function partTraceability(params: {
  partUid?: string;
  customerId?: string;
}): Promise<PartTraceReport> {
  return invoke<PartTraceReport>("part_traceability", {
    partUid: params.partUid ?? null,
    customerId: params.customerId ?? null,
  });
}

// ── S439 (ADR-0090) — Quality: NCR + CAPA ────────────────────────────

/** S439 — non-conformance severity tier. Mirrors `aberp::quality::NcrSeverity`. */
export type NcrSeverity = "critical" | "major" | "minor";

/** S439 — non-conformance category. Mirrors `aberp::quality::NcrCategory`. */
export type NcrCategory =
  | "material"
  | "workmanship"
  | "documentation"
  | "equipment_failure"
  | "operator_error"
  | "supplier_issue"
  | "other";

/** S439 — NCR lifecycle state. Mirrors `aberp::quality::NcrState`. */
export type NcrState =
  | "open"
  | "contained"
  | "under_investigation"
  | "correction_applied"
  | "closed"
  | "escalated";

/** S439 — CAPA effectiveness verdict. Mirrors `aberp::quality::CapaVerdict`. */
export type CapaVerdict = "verified" | "not_effective" | "pending";

/** S439 — one NCR record. Snake_case mirrors `aberp::quality::Ncr`. */
export interface Ncr {
  ncr_id: string;
  discovered_at_utc: string;
  discovered_by_operator: string;
  severity: NcrSeverity;
  category: NcrCategory;
  description: string;
  affected_part_uids: string[];
  affected_wo_ids: string[];
  affected_heat_lots: string[];
  photos: string[];
  state: NcrState;
  closed_at_utc: string | null;
  closed_by_operator: string | null;
}

/** S439 — one append-only NCR state-transition log row. */
export interface NcrTransition {
  seq: number;
  from_state: string;
  to_state: string;
  operator: string;
  at_utc: string;
  note: string;
}

/** S439 — one CAPA record linked to a parent NCR. */
export interface Capa {
  capa_id: string;
  ncr_id: string;
  corrective_action_text: string;
  preventive_action_text: string;
  responsible_operator: string;
  target_close_date: string;
  actual_close_date: string | null;
  effectiveness_review_at_utc: string | null;
  effectiveness_verdict: CapaVerdict;
  effectiveness_comment: string | null;
  approved_by_operator: string | null;
  approved_at_utc: string | null;
  created_at_utc: string;
  created_by_operator: string;
}

/** S439 — NCR detail: the NCR (flattened) + its transition log + linked CAPAs. */
export interface NcrDetail extends Ncr {
  transitions: NcrTransition[];
  capas: Capa[];
}

/** S439 — one base64-encoded operator photo upload (no `data:` URI prefix). */
export interface PhotoUpload {
  filename: string;
  data_base64: string;
}

/** S439 — `GET /api/ncrs` (filterable NCR list, scanned + filtered server-side). */
export async function listNcrs(params: {
  stateFilter?: string;
  severity?: string;
  from?: string;
  to?: string;
  partUid?: string;
}): Promise<{ ncrs: Ncr[] }> {
  return invoke<{ ncrs: Ncr[] }>("list_ncrs", {
    stateFilter: params.stateFilter ?? null,
    severity: params.severity ?? null,
    from: params.from ?? null,
    to: params.to ?? null,
    partUid: params.partUid ?? null,
  });
}

/** S439 — `POST /api/ncrs` (create NCR; photos are base64, prefix stripped). */
export async function createNcr(body: {
  severity: NcrSeverity;
  category: NcrCategory;
  description: string;
  affected_part_uids: string[];
  affected_wo_ids: string[];
  affected_heat_lots: string[];
  photos: PhotoUpload[];
}): Promise<Ncr> {
  return invoke<Ncr>("create_ncr", { body });
}

/** S439 — `GET /api/ncrs/:id` (detail: transitions + linked CAPAs). */
export async function getNcr(ncrId: string): Promise<NcrDetail> {
  return invoke<NcrDetail>("get_ncr", { ncrId });
}

/** S439 — `POST /api/ncrs/:id/transition` (operator state change / escalate). */
export async function transitionNcr(
  ncrId: string,
  body: { to_state: NcrState; note?: string },
): Promise<Ncr> {
  return invoke<Ncr>("transition_ncr", { ncrId, body });
}

/** One audited management sign-off releasing ONE NCR for ONE work order. */
export interface NcrShipmentWaiver {
  waiver_id: string;
  ncr_id: string;
  work_order_id: string;
  approved_by_operator: string;
  reason: string;
  approved_at_utc: string;
  ncr_state_at_waiver: string;
}

/** ADR-0128 — the withdrawal of one waiver. Terminal. */
export interface NcrShipmentWaiverRevocation {
  revocation_id: string;
  waiver_id: string;
  revoked_by_operator: string;
  reason: string;
  revoked_at_utc: string;
}

/**
 * ADR-0090 round 7 — `POST /api/ncrs/:id/shipment-waiver`.
 *
 * The ONLY release path for a shipment blocked by a still-open NCR. Scoped to
 * one `(ncr_id, work_order_id)` pair: a waiver for one NCR releases no other,
 * and one for one work order releases no other.
 */
export async function grantNcrShipmentWaiver(
  ncrId: string,
  body: { work_order_id: string; reason: string },
): Promise<NcrShipmentWaiver> {
  return invoke<NcrShipmentWaiver>("grant_ncr_shipment_waiver", { ncrId, body });
}

/**
 * ADR-0128 — `POST /api/ncr-shipment-waivers/:id/revoke`.
 *
 * TERMINAL: the waiver never disarms the shipment belt again, and a second
 * revocation of the same waiver is refused. Re-permitting the shipment takes a
 * NEW waiver, with its own sign-off.
 */
export async function revokeNcrShipmentWaiver(
  waiverId: string,
  body: { reason: string },
): Promise<NcrShipmentWaiverRevocation> {
  return invoke<NcrShipmentWaiverRevocation>("revoke_ncr_shipment_waiver", {
    waiverId,
    body,
  });
}

/** S439 — `POST /api/ncrs/:id/capas` (create a CAPA for an NCR). */
export async function createCapa(
  ncrId: string,
  body: {
    corrective_action_text: string;
    preventive_action_text: string;
    responsible_operator: string;
    target_close_date: string;
  },
): Promise<Capa> {
  return invoke<Capa>("create_capa", { ncrId, body });
}

/** S439 — `POST /api/capas/:id/approve`. */
export async function approveCapa(capaId: string): Promise<Capa> {
  return invoke<Capa>("approve_capa", { capaId });
}

/** S439 — `POST /api/capas/:id/review` (effectiveness verdict + comment). */
export async function reviewCapa(
  capaId: string,
  body: { verdict: CapaVerdict; comment?: string },
): Promise<Capa> {
  return invoke<Capa>("review_capa", { capaId, body });
}

/** S439 — `POST /api/capas/:id/close` (stamp actual close date). */
export async function closeCapa(capaId: string): Promise<Capa> {
  return invoke<Capa>("close_capa", { capaId });
}

/** S439 — `GET /api/quality-alert` (dashboard banner counts). */
export async function qualityAlert(): Promise<{
  open_count: number;
  escalated_count: number;
}> {
  return invoke<{ open_count: number; escalated_count: number }>(
    "quality_alert",
    {},
  );
}

// ── PR-172 — buyer-facing notes-history typeahead source ─────────────

/** PR-172 — closed-vocab discriminator for the notes-history scope.
 * Each scope feeds a distinct textarea: per-line notes, per-invoice
 * notes, and storno reason. Mirrors the Rust-side
 * `notes_history::NotesHistoryScope`. Wire form is the lowercase
 * kebab string; an unknown value would 400 backend-side. */
export type NotesHistoryScope = "line" | "invoice" | "storno";

/** PR-172 — `GET /api/notes-history?scope=...&limit=...`. Returns the
 * operator's most-recently-used distinct notes for the requested
 * scope, ordered newest-first. Empty array on a fresh tenant. The
 * SPA's NotesAutocomplete component filters the response client-side
 * by a startsWith prefix match on the textarea content. */
export async function listNotesHistory(
  scope: NotesHistoryScope,
  limit?: number,
): Promise<string[]> {
  return invoke<string[]>("list_notes_history", { scope, limit });
}

// ── PR-91 — products master-data CRUD ────────────────────────────────

/** PR-91 — closed-vocab mirror of NAV v3.0's `unitOfMeasureType` enum
 * (sans OWN, which is expressed at the outer [`ProductUnit`] level).
 * Tokens are SCREAMING_SNAKE_CASE on the wire so they agree with the
 * NAV XML body. Pinned by `nav_unit_serde_round_trip_pin` on the Rust
 * side; the SPA reads the wire shape strictly via this typed union so
 * a backend drift surfaces at `npm run check`. See ADR-0046. */
export type NavUnitOfMeasure =
  | "PIECE"
  | "KILOGRAM"
  | "TON"
  | "KWH"
  | "DAY"
  | "HOUR"
  | "MINUTE"
  | "MONTH"
  | "LITER"
  | "KILOMETER"
  | "CUBIC_METER"
  | "METER"
  | "LINEAR_METER"
  | "CARTON"
  | "PACK";

/** PR-91 — product's unit of measure: either one of NAV's enum tokens
 * or a free-text label that the future NAV emitter will render as
 * `OWN` + `<unitOfMeasureOwn>{label}</...>`. Wire form is the Rust
 * internally-tagged serde shape (`{"kind":"Nav","value":"PIECE"}` /
 * `{"kind":"Own","value":"liter@15C"}`).
 *
 * The canonical Own case is `liter@15C` — temperature-corrected litre
 * (fuel measure); NAV has plain LITER but no temperature-corrected
 * variant. See ADR-0046 for the closed-vocab + escape-hatch rationale. */
export type ProductUnit =
  | { kind: "Nav"; value: NavUnitOfMeasure }
  | { kind: "Own"; value: string };

/** PR-91 — single product row. Snake_case JSON mirrors
 * `aberp::products::Product`.
 *
 * S231 / PR-227 / ADR-0061 — the GET /api/products and
 * GET /api/products/:id responses now include the optional inventory
 * cache fields per ADR-0061 §6. They are OPTIONAL on the TS side so
 * the create/update responses (which do not carry inventory data
 * yet) continue to type-check; the products-list and product-detail
 * consumers always receive them populated from the backend. The
 * dashboard chip reads `is_low_stock` straight off the wire per
 * CLAUDE.md rule 5 (the SPA does not duplicate the rule logic). */
export interface Product {
  /** Prefixed-ULID `prd_<26-char-ULID>`. */
  id: string;
  name: string;
  unit: ProductUnit;
  currency: Currency;
  /** Unit price in the currency's minor units (HUF: whole forints,
   * EUR: cents) per ADR-0037. The SPA parses operator input via
   * PR-88's `parseAmountToMinor` rule (bare ints are WHOLE major
   * units; cents only when an explicit separator is typed). */
  unit_price_minor: number;
  created_at: string;
  updated_at: string;
  deleted_at: string | null;
  /** S231 / PR-227 — Decimal-as-string per ADR-0061 §1. */
  stock_qty?: string;
  /** S231 / PR-227 — Decimal-as-string per ADR-0061 §1. */
  min_stock?: string;
  /** S231 / PR-227 — free-text v1; multi-cell deferred. */
  bin_location?: string | null;
  /** S231 / PR-227 — RFC3339 UTC of the most recent movement. */
  last_movement_at?: string | null;
  /** S231 / PR-227 — derived `stock_qty < min_stock` per ADR-0061 §3. */
  is_low_stock?: boolean;
}

/** PR-91 — request body for `POST /api/products` + `PUT /api/products/:id`. */
export interface ProductInputs {
  name: string;
  unit: ProductUnit;
  currency: Currency;
  unit_price_minor: number;
}

/** PR-91 — `GET /api/products[?search=]`. Case-insensitive prefix
 * filter on `name`. */
export async function listProducts(search?: string): Promise<Product[]> {
  const trimmed = search?.trim();
  const args = trimmed && trimmed.length > 0 ? { search: trimmed } : {};
  return invoke<Product[]>("list_products", args);
}

/** PR-91 — `GET /api/products/:id`. */
export async function getProduct(productId: string): Promise<Product> {
  return invoke<Product>("get_product", { productId });
}

/** PR-91 — `POST /api/products`. */
export async function createProduct(body: ProductInputs): Promise<Product> {
  return invoke<Product>("create_product", { body });
}

/** PR-91 — `PUT /api/products/:id`. */
export async function updateProduct(
  productId: string,
  body: ProductInputs,
): Promise<Product> {
  return invoke<Product>("update_product", { productId, body });
}

/** PR-91 — `DELETE /api/products/:id`. Soft-delete (mirrors
 * `deletePartner` per A182 — historical references stay resolvable). */
export async function deleteProduct(productId: string): Promise<void> {
  await invoke<void>("delete_product", { productId });
}

// ── S231 / PR-227 / ADR-0061 — Stage 3 Phase γ Inventory v1 ─────────

/** S231 — closed-vocab reason on `stock_movements`. Mirror of
 * `aberp_inventory::MovementReason` (snake_case storage strings per
 * ADR-0061 §2). */
export type StockMovementReason =
  | "receipt"
  | "bom_consumption"
  | "wo_completion"
  | "adjustment"
  | "dispatch"
  | "scrap";

/** S231 — closed-vocab ref-kind on `stock_movements`. Mirror of
 * `aberp_inventory::MovementRefKind`. */
export type StockMovementRefKind =
  | "work_order"
  | "qa_inspection"
  | "dispatch"
  | "invoice"
  | "manual";

/** S231 — one row from `stock_movements`. Snake_case mirror of
 * `aberp_inventory::StockMovement`. `qty_delta` is Decimal-as-string
 * per ADR-0061 §1 so JS clients do not lose precision. */
export interface StockMovement {
  movement_id: string;
  product_id: string;
  qty_delta: string;
  reason: StockMovementReason;
  ref_kind: StockMovementRefKind | null;
  ref_id: string | null;
  at_iso8601: string;
  operator: string;
  idempotency_key: string;
  notes: string | null;
}

/** S231 — POST /api/products/:id/stock-movements body. The SPA form
 * collects qty_delta + reason + notes and mints the idempotency_key
 * client-side per the F8 pattern. */
export interface CreateStockMovementInputs {
  qty_delta: string;
  reason: StockMovementReason;
  idempotency_key: string;
  notes?: string;
}

/** S231 — one row from GET /api/products/low-stock per ADR-0061 §3
 * virtual view. */
export interface LowStockRow {
  product_id: string;
  name: string;
  stock_qty: string;
  min_stock: string;
  bin_location: string | null;
}

/** S231 — `GET /api/products/:id/stock-movements?limit=&offset=`.
 * Pagination caps at 500 on the backend per
 * [[trust-code-not-operator]]; 100 is the default page size. */
export async function listStockMovements(
  productId: string,
  limit?: number,
  offset?: number,
): Promise<StockMovement[]> {
  return invoke<StockMovement[]>("list_stock_movements", {
    productId,
    limit,
    offset,
  });
}

/** S231 — `POST /api/products/:id/stock-movements`. The route layer
 * enforces the reason-sign matrix + the manual-form closed vocab
 * (Receipt / Adjustment / Scrap only) per ADR-0061 §6. A wrong-sign
 * POST surfaces as a 400 with a structured body. */
export async function createStockMovement(
  productId: string,
  body: CreateStockMovementInputs,
): Promise<StockMovement> {
  return invoke<StockMovement>("create_stock_movement", { productId, body });
}

/** S231 — `GET /api/products/low-stock`. ADR-0061 §3 virtual view —
 * products where the cached `stock_qty < min_stock`. Ordered by
 * deficit (most critical first). */
export async function listLowStockProducts(): Promise<LowStockRow[]> {
  return invoke<LowStockRow[]>("list_low_stock_products", {});
}

// ── S232 / PR-228 / ADR-0062 — Stage 3 Phase γ Work Orders v1 ────────

/** S232 — closed-vocab WO state per ADR-0062 §2. Snake_case storage
 * strings match `aberp_work_orders::WorkOrderState::as_str`. */
export type WorkOrderState =
  | "created"
  | "released"
  | "in_progress"
  | "completed"
  | "cancelled"
  | "on_hold";

/** S232 — closed-vocab WO action per ADR-0062 §3. The action a SPA
 * button (or future adapter event) submits to the transitions
 * endpoint. */
export type WoAction =
  | "release"
  | "start"
  | "complete"
  | "cancel"
  | "hold"
  | "resume";

/** S232 — closed-vocab per-operation state per ADR-0062 §2. */
export type RoutingOpState = "pending" | "active" | "completed" | "skipped";

/** S232 — one row from `work_orders`. Snake_case JSON mirror of
 * `aberp_work_orders::WorkOrder`. Decimal-as-string per
 * [[decimal-quantity-s157]]. */
export interface WorkOrder {
  wo_id: string;
  wo_number: string;
  product_id: string;
  qty_target: string;
  state: WorkOrderState;
  created_at: string;
  released_at: string | null;
  started_at: string | null;
  completed_at: string | null;
  cancelled_at: string | null;
  hold_reason: string | null;
  notes: string | null;
}

/** S232 — one routing operation. */
export interface RoutingOp {
  routing_op_id: string;
  wo_id: string;
  sequence: number;
  op_name: string;
  est_time_min: number | null;
  est_cost_huf: string | null;
  state: RoutingOpState;
  started_at: string | null;
  completed_at: string | null;
}

/** S232 — one BOM line. */
export interface BomLine {
  bom_line_id: string;
  product_id: string;
  component_id: string;
  qty_per_unit: string;
  created_at: string;
  retired_at: string | null;
}

/** S232 — POST /api/work-orders body. */
export interface CreateWorkOrderBody {
  wo_number: string;
  product_id: string;
  qty_target: string;
  notes?: string | null;
  routing_ops: CreateRoutingOpBody[];
  idempotency_key: string;
}

export interface CreateRoutingOpBody {
  op_name: string;
  est_time_min?: number | null;
  est_cost_huf?: string | null;
}

/** S232 — POST /api/work-orders response. */
export interface CreateWorkOrderResponse {
  work_order: WorkOrder;
  routing_ops: RoutingOp[];
}

/** S232 — GET /api/work-orders/:id response shape (WO + ops + active
 * BOM snapshot). */
export interface WorkOrderDetailResponse {
  work_order: WorkOrder;
  routing_ops: RoutingOp[];
  bom: BomLine[];
  /** S438 — per-unit part marks recorded for this WO (empty until marked). */
  part_marks: PartMark[];
  /** S438 — true when the customer is defense/aerospace (Mark parts + gate). */
  part_marking_required: boolean;
  /** S438 — how many discrete units the WO qty_target represents. */
  part_units_expected: number;
  /** S438 — resolved customer segment ("defense"/"aerospace"/…), when one. */
  customer_type: string | null;
}

/** S438 — one marked unit on a WO. The part UID + DataMatrix payload are
 * minted server-side; the serial is operator-typed or auto-derived. */
export interface PartMark {
  wo_id: string;
  unit_index: number;
  part_uid: string;
  serial_number: string;
  data_matrix_payload: string;
  heat_lot_reference: string | null;
  marked_at_utc: string;
  marked_by_operator: string;
}

/** S232 — POST /api/work-orders/:id/transitions body. */
export interface TransitionWorkOrderBody {
  action: WoAction;
  reason?: string | null;
  idempotency_key: string;
}

/** S232 — POST /api/work-orders/:id/transitions response. */
export interface TransitionWorkOrderResponse {
  work_order: WorkOrder;
  warnings?: string[];
}

/** S232 — PUT BOM body: full-replace the active BOM rows. */
export interface PutProductBomBody {
  lines: PutProductBomLine[];
}

export interface PutProductBomLine {
  component_id: string;
  qty_per_unit: string;
}

/** S232 — `GET /api/work-orders[?state=&limit=&offset=]`. */
export async function listWorkOrders(
  stateFilter?: WorkOrderState | null,
  limit?: number,
  offset?: number,
): Promise<WorkOrder[]> {
  return invoke<WorkOrder[]>("list_work_orders", {
    stateFilter: stateFilter ?? null,
    limit: limit ?? null,
    offset: offset ?? null,
  });
}

/** S232 — `POST /api/work-orders`. */
export async function createWorkOrder(
  body: CreateWorkOrderBody,
): Promise<CreateWorkOrderResponse> {
  return invoke<CreateWorkOrderResponse>("create_work_order", { body });
}

/** S232 — `GET /api/work-orders/:id`. */
export async function getWorkOrder(
  woId: string,
): Promise<WorkOrderDetailResponse> {
  return invoke<WorkOrderDetailResponse>("get_work_order", { woId });
}

/** S232 — `POST /api/work-orders/:id/transitions`. */
export async function transitionWorkOrder(
  woId: string,
  body: TransitionWorkOrderBody,
): Promise<TransitionWorkOrderResponse> {
  return invoke<TransitionWorkOrderResponse>("transition_work_order", {
    woId,
    body,
  });
}

/** S232 — `GET /api/products/:id/bom`. */
export async function getProductBom(productId: string): Promise<BomLine[]> {
  return invoke<BomLine[]>("get_product_bom", { productId });
}

/** S232 — `POST /api/products/:id/bom`. Replace active BOM lines. */
export async function putProductBom(
  productId: string,
  body: PutProductBomBody,
): Promise<BomLine[]> {
  return invoke<BomLine[]>("put_product_bom", { productId, body });
}

// ── S233 / PR-229 / ADR-0063 — Stage 3 Phase γ QA queue v1 ──────────

/** S233 — closed-vocab inspection state per ADR-0063 §1. Snake_case
 * storage strings match `aberp_qa::QaState::as_str`. */
export type QaState =
  | "pending"
  | "passed"
  | "failed"
  | "reworking"
  | "disposed";

/** S233 — closed-vocab decision verb per ADR-0063 §3. */
export type QaDecision = "pass" | "fail" | "rework" | "dispose";

/** S233 — one row from `qa_inspections`. Snake_case JSON mirror of
 * `aberp_qa::QaInspection`. */
export interface QaInspection {
  qa_id: string;
  wo_id: string;
  routing_op_id: string;
  state: QaState;
  decided_at: string | null;
  decided_by: string | null;
  reason: string | null;
  measurement: string | null;
  source_event_id: string | null;
  created_at: string;
  superseded_by: string | null;
}

/** S233 — `POST /api/qa-inspections/:id/decisions` body. */
export interface DecideQaInspectionBody {
  decision: QaDecision;
  reason?: string | null;
  measurement?: string | null;
  idempotency_key: string;
}

/** S233 — `POST /api/qa-inspections/:id/decisions` response. */
export interface DecideQaInspectionResponse {
  inspection: QaInspection;
  superseded_qa_id: string | null;
  rework_flipped_routing_op_back_to_active: boolean;
  disposed_emitted_scrap_movement: boolean;
  /** S264 / PR-253 (F7) — set when this Pass satisfied the QA gate but
   * the parent WO could not auto-complete because it is not InProgress
   * (typically `on_hold` — the operator parked it). The operator must
   * Resume the WO and complete it; pre-S264 this was a silent no-op. */
  wo_auto_complete_blocked: { wo_id: string; wo_state: string } | null;
}

/** S233 — `GET /api/qa-inspections[?state=&limit=&offset=]`. */
export async function listQaInspections(
  stateFilter?: QaState | null,
  limit?: number,
  offset?: number,
): Promise<QaInspection[]> {
  return invoke<QaInspection[]>("list_qa_inspections", {
    stateFilter: stateFilter ?? null,
    limit: limit ?? null,
    offset: offset ?? null,
  });
}

/** S233 — `GET /api/qa-inspections/:id`. */
export async function getQaInspection(qaId: string): Promise<QaInspection> {
  return invoke<QaInspection>("get_qa_inspection", { qaId });
}

/** S233 — `POST /api/qa-inspections/:id/decisions`. */
export async function decideQaInspection(
  qaId: string,
  body: DecideQaInspectionBody,
): Promise<DecideQaInspectionResponse> {
  return invoke<DecideQaInspectionResponse>("decide_qa_inspection", {
    qaId,
    body,
  });
}

// ── S234 / PR-230 / ADR-0064 — Stage 3 Phase γ Dispatch board v1 ────

/** S234 — closed-vocab dispatch state per ADR-0064 §1. Snake_case
 * storage strings match `aberp_dispatch::DispatchState::as_str`. */
export type DispatchState = "drafted" | "shipped" | "cancelled";

/** S234 — closed-vocab carrier per ADR-0064 §1. Snake_case storage
 * strings match `aberp_dispatch::CarrierKind::as_str`. New carriers
 * go in by enum extension; free text is refused at the wire boundary
 * per ADR-0064 §"Invariants pinned" #8. */
export type CarrierKind =
  | "self_delivery"
  | "customer_pickup"
  | "magyar_posta"
  | "gls"
  | "dpd"
  | "foxpost"
  | "other";

/** S234 — one row from `dispatches`. Snake_case JSON mirror of
 * `aberp_dispatch::Dispatch`. */
export interface Dispatch {
  dsp_id: string;
  wo_id: string;
  partner_id: string;
  state: DispatchState;
  created_at: string;
  shipped_at: string | null;
  cancelled_at: string | null;
  carrier_kind: CarrierKind | null;
  tracking_number: string | null;
  spawned_invoice_id: string | null;
  notes: string | null;
}

/** S234 — one row from the eligible-WO read view per ADR-0064 §2. */
export interface EligibleWorkOrder {
  wo_id: string;
  wo_number: string;
  product_id: string;
  qty_target: string;
  completed_at: string;
}

/** S234 — `POST /api/dispatches` body. */
export interface CreateDispatchBody {
  wo_id: string;
  partner_id: string;
  notes?: string | null;
  idempotency_key: string;
}

/** S234 — `POST /api/dispatches/:id/ship` body. */
export interface MarkDispatchShippedBody {
  carrier_kind: CarrierKind;
  tracking_number?: string | null;
  shipped_at?: string | null;
  idempotency_key: string;
}

/** S234 — `POST /api/dispatches/:id/ship` response. */
export interface MarkDispatchShippedResponse {
  dispatch: Dispatch;
  /** `Some(invoice_id)` when the injected spawner produced a draft;
   * `null` for the v1 NoopInvoiceSpawner posture pending PR-230b. */
  spawned_invoice_id: string | null;
  stock_movement_id: string;
}

/** S234 — `GET /api/dispatches[?state=&limit=&offset=]`. */
export async function listDispatches(
  stateFilter?: DispatchState | null,
  limit?: number,
  offset?: number,
): Promise<Dispatch[]> {
  return invoke<Dispatch[]>("list_dispatches", {
    stateFilter: stateFilter ?? null,
    limit: limit ?? null,
    offset: offset ?? null,
  });
}

/** S234 — `GET /api/dispatches/:id`. */
export async function getDispatch(dspId: string): Promise<Dispatch> {
  return invoke<Dispatch>("get_dispatch", { dspId });
}

/** S234 — `GET /api/dispatches/eligible-work-orders[?limit=]`. */
export async function listEligibleWorkOrders(
  limit?: number,
): Promise<EligibleWorkOrder[]> {
  return invoke<EligibleWorkOrder[]>("list_eligible_work_orders", {
    limit: limit ?? null,
  });
}

/** S234 — `POST /api/dispatches`. */
export async function createDispatch(body: CreateDispatchBody): Promise<Dispatch> {
  return invoke<Dispatch>("create_dispatch", { body });
}

/** S234 — `POST /api/dispatches/:id/ship`. Atomic per ADR-0064 §4 +
 * §5 + invariant #1. */
export async function markDispatchShipped(
  dspId: string,
  body: MarkDispatchShippedBody,
): Promise<MarkDispatchShippedResponse> {
  return invoke<MarkDispatchShippedResponse>("mark_dispatch_shipped", {
    dspId,
    body,
  });
}

/** S234 — `POST /api/dispatches/:id/cancel`. Valid only from Drafted. */
export async function cancelDispatch(dspId: string): Promise<Dispatch> {
  return invoke<Dispatch>("cancel_dispatch", { dspId });
}

// ── S233 / PR-229 Part A — per-routing-op Complete cascade ──────────

/** S233 — closed-vocab per-op action; v1 just `complete`. */
export type RoutingOpAction = "complete";

/** S233 — `POST /api/work-orders/:wo_id/routing-ops/:op_id/transitions`
 * body. */
export interface TransitionRoutingOpBody {
  action: RoutingOpAction;
  idempotency_key: string;
}

/** S233 — `POST .../routing-ops/:op_id/transitions` response. */
export interface TransitionRoutingOpResponse {
  routing_op: RoutingOp;
  next_op_activated: RoutingOp | null;
  /** The auto-created Pending QA inspection id (ADR-0063 §2). */
  qa_inspection_id: string;
}

/** S233 — `POST /api/work-orders/:wo_id/routing-ops/:op_id/transitions`. */
export async function transitionRoutingOp(
  woId: string,
  opId: string,
  body: TransitionRoutingOpBody,
): Promise<TransitionRoutingOpResponse> {
  return invoke<TransitionRoutingOpResponse>("transition_routing_op", {
    woId,
    opId,
    body,
  });
}

// ── PR-72 / session-94 — multi-bank-account routes (PR-B) ─────────────

/** PR-72 / session-94 — closed-vocab currency on a bank-account row.
 * Mirror of the Rust-side ADR-0037 `Currency` enum. Pinned by the
 * Rust round-trip pins on `Currency::iso_code`; the SPA's TS-strict
 * consumption catches a backend drift at `npm run check`. */
export type SellerBankCurrency = "HUF" | "EUR";

/** PR-72 / session-94 — one bank-account row. Snake_case JSON mirrors
 * the Rust-side `serve::SellerBankResponse`. `id` is the deterministic
 * `bnk_<26-char-ULID>` derived over `(currency, account_number)`. */
export interface SellerBankResponse {
  id: string;
  currency: SellerBankCurrency;
  account_number: string;
  bank_name: string;
  swift_bic: string;
  is_default: boolean;
}

/** PR-72 / session-94 — list / mutation response shape. Always carries
 * the full updated collection so the SPA re-renders the list view
 * from one source of truth after every mutation (one round-trip, not
 * two). */
export interface SellerBanksListResponse {
  banks: SellerBankResponse[];
}

/** PR-72 / session-94 — request body for create + update. Snake_case
 * to match the Rust-side `serve::SellerBankInputs`. `set_as_default`
 * is only meaningful on the POST + PUT paths; the dedicated
 * set-default route has no body. */
export interface SellerBankInputs {
  currency: SellerBankCurrency;
  account_number: string;
  bank_name: string;
  swift_bic: string;
  set_as_default: boolean;
}

/** PR-72 / session-94 — per-field error from the typed 400 body.
 * Field names are camelCase to match the form input names in
 * TenantSettings + SellerConfigWizard's bank-row composer. */
export interface SellerBankFieldError {
  field: string;
  message: string;
}

/** PR-72 / session-94 — typed 400 body. Discriminant matches the
 * setup-seller-info + partners routes so the existing parser
 * pattern can be reused for the bank-account form. */
export interface SellerBankValidationErrorBody {
  error: "validation_failed";
  fields: SellerBankFieldError[];
}

/** PR-72 / session-94 — `GET /api/seller/banks`. The TenantSettings
 * "Bank accounts" subsection calls this on open. */
export async function listSellerBanks(): Promise<SellerBanksListResponse> {
  return invoke<SellerBanksListResponse>("list_seller_banks");
}

/** PR-72 / session-94 — `POST /api/seller/banks`. The "Add bank
 * account" modal POSTs the composed inputs body here. */
export async function createSellerBank(
  body: SellerBankInputs,
): Promise<SellerBanksListResponse> {
  return invoke<SellerBanksListResponse>("create_seller_bank", { body });
}

/** PR-72 / session-94 — `PUT /api/seller/banks/:id`. The "Edit"
 * affordance PUTs here. `set_as_default` MUST be `false` on this path
 * — the route preserves the existing flag and ignores the input
 * value; the dedicated set-default route owns the flip intent. */
export async function updateSellerBank(
  bankId: string,
  body: SellerBankInputs,
): Promise<SellerBanksListResponse> {
  return invoke<SellerBanksListResponse>("update_seller_bank", {
    bankId,
    body,
  });
}

/** PR-72 / session-94 — `POST /api/seller/banks/:id/set-default`.
 * Flips the marked default to this entry for its currency; demotes
 * the previous default in the same write. */
export async function setDefaultSellerBank(
  bankId: string,
): Promise<SellerBanksListResponse> {
  return invoke<SellerBanksListResponse>("set_default_seller_bank", { bankId });
}

/** PR-72 / session-94 — `DELETE /api/seller/banks/:id`. Returns the
 * updated collection on success. Surfaces 409 Conflict if the delete
 * would leave the currency unrepresented while other currencies still
 * have entries (see the brief's explicit refusal rule). */
export async function deleteSellerBank(
  bankId: string,
): Promise<SellerBanksListResponse> {
  return invoke<SellerBanksListResponse>("delete_seller_bank", { bankId });
}

import type { NumberingTemplate } from "./invoice-numbering";

/** PR-89 — `GET /api/seller/numbering`. Returns the operator-
 * configured invoice-number template (or the default INV-default/NNNNN
 * shape when no `[seller.numbering]` section is present in
 * seller.toml). */
export async function getSellerNumbering(): Promise<NumberingTemplate> {
  return invoke<NumberingTemplate>("get_seller_numbering");
}

/** PR-89 — `PUT /api/seller/numbering`. The Invoice numbering builder
 * PUTs the operator-assembled template here. Backend validates
 * (closed-vocab on kinds + reset policy, NAV-charset on Literal
 * segments, exactly-one-counter) and atomically replaces the
 * `[seller.numbering]` section of seller.toml. Returns the validated
 * (canonical) template on success; 422 on validation failure. */
export async function putSellerNumbering(
  body: NumberingTemplate,
): Promise<NumberingTemplate> {
  return invoke<NumberingTemplate>("put_seller_numbering", { body });
}

// ── PR-92 / ADR-0047 — SMTP email delivery ─────────────────────────

/** PR-92 / ADR-0047 — closed-vocab SMTP transport security. NO
 * plaintext variant — TLS is mandatory; the backend rejects any
 * other token. */
export type SmtpSecurity = "StartTls" | "Tls";

/** PR-92 — wire shape of GET /api/smtp-config when no
 * `[seller.smtp]` is configured. The SPA renders an empty form. */
export interface SmtpConfigGetEmpty {
  configured: false;
  passwordSet: boolean;
}

/** PR-92 — wire shape of GET /api/smtp-config when SMTP is
 * configured. NEVER carries the password — the backend reports a
 * `passwordSet` boolean instead. */
export interface SmtpConfigGetPopulated {
  configured?: true;
  host: string;
  port: number;
  fromAddress: string;
  fromDisplayName?: string | null;
  username: string;
  security: SmtpSecurity;
  attachXml: boolean;
  passwordSet: boolean;
}

export type SmtpConfigGetResponse =
  | SmtpConfigGetEmpty
  | SmtpConfigGetPopulated;

/** PR-92 — wire body for PUT /api/smtp-config. `password` is
 * optional: `null` / absent leaves the existing keychain entry
 * untouched (so the operator can rotate non-secret fields without
 * re-typing the password). */
export interface SmtpConfigPutBody {
  host: string;
  port: number;
  fromAddress: string;
  fromDisplayName?: string | null;
  username: string;
  security: SmtpSecurity;
  attachXml: boolean;
  password?: string | null;
}

/** PR-92 — fetch the current SMTP config + keychain password status. */
export async function getSmtpConfig(): Promise<SmtpConfigGetResponse> {
  return invoke<SmtpConfigGetResponse>("get_smtp_config");
}

/** PR-92 — write the SMTP config (merge-not-replace on seller.toml)
 * + optionally rotate the password in the keychain. */
export async function putSmtpConfig(
  body: SmtpConfigPutBody,
): Promise<SmtpConfigGetPopulated> {
  return invoke<SmtpConfigGetPopulated>("put_smtp_config", { body });
}

/** PR-92 — operator-clicked manual send button on InvoiceDetail.
 * Returns the same EmailRouteOutcome shape the auto-send-after-issue
 * surfaces, so a single TS interface drives both renderers. */
export async function emailInvoiceToBuyer(
  invoiceId: string,
): Promise<EmailRouteOutcome> {
  return invoke<EmailRouteOutcome>("email_invoice_to_buyer", { invoiceId });
}

/** PR-98 — outcome of the SMTP test-connection probe. Mirrors
 * `serve::SmtpTestOutcome` on the backend. Shape mirrors
 * [`EmailRouteOutcome`] so the same banner-rendering helper can be
 * reused on both surfaces. */
export interface SmtpTestOutcome {
  /** Closed-vocab: `"succeeded"` | `"failed"`. */
  outcome: "succeeded" | "failed";
  /** Closed-vocab error class on failure; absent on success. */
  error_class?:
    | "transport"
    | "tls"
    | "auth"
    | "recipient_rejected"
    | "compose"
    | "other";
  /** Operator-readable detail on failure; absent on success. */
  error_detail?: string;
}

/** PR-98 — TenantSettings "Test connection" button. POSTs the same
 * `SmtpConfigPutBody` shape as `putSmtpConfig` but the backend runs
 * the TLS handshake + AUTH + NOOP without sending mail or persisting
 * anything. Leaving `password` empty / null tests against the
 * existing keychain entry. */
export async function testSmtpConnection(
  body: SmtpConfigPutBody,
): Promise<SmtpTestOutcome> {
  return invoke<SmtpTestOutcome>("test_smtp_connection", { body });
}

// ── PR-179 / session-179 — AP module SPA surface ────────────────────
//
// Mirrors `apps/aberp/src/incoming_invoices.rs::IncomingInvoice` 1:1.
// Currency rides as `string` not `Currency` because the backend stores
// the raw column verbatim — the IncomingInvoiceList component coerces
// it to the closed-vocab union at render time (so a future supplier
// invoice in GBP renders muted rather than crashing the table).
export interface IncomingInvoice {
  id: string;
  supplier_tax_number: string;
  supplier_name: string;
  supplier_address: string | null;
  nav_invoice_number: string;
  issue_date: string;
  delivery_date: string | null;
  payment_deadline: string | null;
  total_net_minor: number;
  total_vat_minor: number;
  total_gross_minor: number;
  currency: string;
  /** Closed-vocab string: `"Outstanding"` | `"Paid"` | `"Irrelevant"`.
   * A backend that drifts to a fourth label surfaces as the muted
   * "Unknown" chip per CLAUDE.md rule 12 — visible miss, not a crash. */
  local_status: string;
  irrelevant_reason: string | null;
  nav_xml_path: string | null;
  created_at: string;
  updated_at: string;
}

/** Mirrors `serve::MarkIncomingStatusResponse`. */
export interface MarkIncomingStatusResponse {
  id: string;
  from_status: string;
  to_status: string;
  reason: string | null;
  entries_verified: number;
}

/** Mirrors `serve::SyncIncomingNowResponse`. */
export interface SyncIncomingNowResponse {
  /** `"ok"` on a clean cycle; `"error"` on loud-fail. */
  status: "ok" | "error";
  ingested_count: number;
  skipped_count: number;
  pages_walked: number;
  elapsed_ms: number;
  date_from: string;
  date_to: string;
  /** `null` on success; verbatim NAV diagnostic on failure. */
  error: string | null;
}

export async function listIncomingInvoices(): Promise<IncomingInvoice[]> {
  return invoke<IncomingInvoice[]>("list_incoming_invoices");
}

export async function markIncomingPaid(
  incomingId: string,
): Promise<MarkIncomingStatusResponse> {
  return invoke<MarkIncomingStatusResponse>("mark_incoming_paid", { incomingId });
}

export async function markIncomingOutstanding(
  incomingId: string,
): Promise<MarkIncomingStatusResponse> {
  return invoke<MarkIncomingStatusResponse>("mark_incoming_outstanding", {
    incomingId,
  });
}

export async function markIncomingIrrelevant(
  incomingId: string,
  reason: string,
): Promise<MarkIncomingStatusResponse> {
  return invoke<MarkIncomingStatusResponse>("mark_incoming_irrelevant", {
    incomingId,
    body: { reason },
  });
}

export async function syncIncomingInvoicesNow(): Promise<SyncIncomingNowResponse> {
  return invoke<SyncIncomingNowResponse>("sync_incoming_invoices_now");
}

/** S197 / PR-197 — fetch the raw NAV InvoiceData XML bytes for one
 * AP-side row whose `nav_xml_path` is populated. The backend serves
 * `application/xml`; the Tauri command relays the bytes as
 * `Vec<u8>` and we re-wrap them in a `Blob` for the browser-native
 * save dialog (same posture as `downloadInvoicePdf`). Errors (404
 * when `nav_xml_path` is still NULL, 500 on disk read failure)
 * propagate as the rejected promise per the existing AP-action
 * surface. */
export async function downloadIncomingXml(incomingId: string): Promise<Blob> {
  const bytes = await invoke<number[]>("download_incoming_xml", {
    incomingId,
  });
  return new Blob([new Uint8Array(bytes)], { type: "application/xml" });
}

// ── S180 / PR-180 — NAV-as-DR restore wizard ────────────────────────

/** Mirror of `restore_from_nav_outgoing::RestoreSummary`. The wizard
 * renders every field; a backend rename surfaces at `npm run check`. */
export interface RestoreSummary {
  year: number;
  restored: number;
  skipped: number;
  errored: number;
  pages_walked: number;
  elapsed_ms: number;
  /** S196 — partner/product catalog-extraction counters (additive). */
  partners_restored?: number;
  products_restored?: number;
  /** S261 / PR-250 — SHA-256 of the sorted NAV invoice-number list +
   * the distinct NAV-invoice count the checksum covers. Stamped on the
   * `RestoreFromNavRun` audit entry; shown on the wizard's Done step. */
  checksum?: string;
  nav_invoice_count?: number;
}

/** S261 / PR-250 — one missing-serial anomaly in NAV's returned set.
 * Mirror of `restore_from_nav_outgoing::GapWarning`. */
export interface GapWarning {
  series_prefix: string;
  missing_number: string;
}

/** S261 / PR-250 — mirror of `restore_from_nav_outgoing::RestorePreview`.
 * The read-only dry-run answer: WHAT a confirm would import. */
export interface RestorePreview {
  year: number;
  nav_invoice_count: number;
  new_invoice_count: number;
  already_present_count: number;
  new_partner_count: number;
  new_product_count: number;
  gaps: GapWarning[];
  gaps_truncated: boolean;
  checksum: string;
  pages_walked: number;
  extraction_errored: number;
  sample_new_numbers: string[];
  elapsed_ms: number;
}

/** S261 / PR-250 — mirror of `restore_from_nav_outgoing::RestoreLock`. */
export interface RestoreLock {
  acquired_at: string;
  operator: string;
  year: number;
}

/** Mirror of `restore_from_nav_outgoing::RestoredInvoice` — one
 * row in the local `restored_invoice` table. */
export interface RestoredInvoice {
  id: string;
  source_nav_invoice_number: string;
  source_nav_transaction_id: string | null;
  issue_date: string;
  total_net_minor: number;
  total_vat_minor: number;
  total_gross_minor: number;
  currency: Currency;
  restore_year: number;
  created_at: string;
}

/** S186 / PR-186 — the backend now REQUIRES a `confirm_token` field
 * equal to the literal `"RESTORE"`. The wizard already gates submit
 * on `isRestoreConfirmed`, so by the time this call fires the
 * operator has typed the token; we forward it verbatim so the
 * backend's equality check (mirroring `isRestoreConfirmed`) passes.
 * Missing or mismatched → 400 from the backend. */
export async function restoreFromNavOutgoing(
  year: number,
  confirmToken: string,
): Promise<RestoreSummary> {
  return invoke<RestoreSummary>("restore_from_nav_outgoing", {
    body: { year, confirm_token: confirmToken },
  });
}

export async function listRestoredInvoices(): Promise<RestoredInvoice[]> {
  return invoke<RestoredInvoice[]>("list_restored_invoices");
}

/** S261 / PR-250 — read-only Preview (dry-run). Walks NAV, computes
 * would-import counts + gap warnings + checksum, writes NOTHING. No
 * confirm token (it does not mutate). */
export async function restoreFromNavPreview(year: number): Promise<RestorePreview> {
  return invoke<RestorePreview>("restore_from_nav_preview", { body: { year } });
}

/** S261 / PR-250 — restore-in-progress lock status. `null` when no
 * restore is running (the steady state). Drives the global "Restore in
 * progress" banner + the boot-crash-recovery surface. */
export async function restoreLockStatus(): Promise<RestoreLock | null> {
  const res = await invoke<{ lock: RestoreLock | null }>("restore_lock_status");
  return res.lock;
}

/** S261 / PR-250 — abandon a held restore lock (crash recovery). Gated
 * on the same typed RESTORE ceremony token as a confirm. */
export async function restoreLockAbandon(confirmToken: string): Promise<void> {
  await invoke<{ abandoned: boolean }>("restore_lock_abandon", {
    body: { confirm_token: confirmToken },
  });
}

/** S220 / PR-217 — `POST /api/restored-invoices/:id/partner`.
 *
 * Operator-paced manual partner link on a restored ExtNav row. Per
 * [[aberp-extnav-partner-nav-gap]] NAV does not expose buyer info for
 * invoices submitted via other software, so the backfill cannot
 * populate `customer_name` for those rows; the SPA partner-picker
 * modal calls this to annotate from the operator's own records.
 *
 * Pass `partnerId === null` to clear an existing link (the row falls
 * back to NULL `customer_name` and renders as the em-dash again).
 *
 * Returns the post-write denormalized snapshot so the caller can
 * refresh the row inline without a second list-restored round trip.
 */
export interface RestoredPartnerSnapshot {
  partner_id: string | null;
  customer_name: string | null;
  customer_tax_number: string | null;
  customer_vat_status: string | null;
}

export async function setRestoredPartner(
  restoredId: string,
  partnerId: string | null,
): Promise<RestoredPartnerSnapshot> {
  return invoke<RestoredPartnerSnapshot>("set_restored_partner", {
    restoredId,
    body: { partner_id: partnerId },
  });
}

// ── S211 / PR-210 — Quote intake config + queue ─────────────────────

/** Most-recent `QuoteIntakePollCompleted` audit summary, surfaced by the
 * Tenant Settings status panel. `null` when the daemon has never
 * emitted (a pure-zero cycle is silent per crate `should_emit`). */
export interface QuoteIntakeLastPoll {
  at: string;
  trigger: string;
  fetched_count: number;
  created_count: number;
  skipped_duplicate_count: number;
  writeback_retried_count: number;
  writeback_failed_count: number;
  failed_count: number;
  elapsed_ms: number;
  error?: string | null;
}

/** `GET /api/quote-intake/config` shape. The bearer token NEVER round-
 * trips through the SPA — `has_token` is the only signal the operator
 * sees about its presence. `env_override_active` is `true` when env
 * vars are providing the live daemon config; the SPA shows the form
 * read-only in that state because a save would silently lose to the
 * env var on the next boot. */
export interface QuoteIntakeConfigResponse {
  enabled: boolean;
  base_url: string | null;
  poll_interval_secs: number;
  has_token: boolean;
  env_override_active: boolean;
  last_poll?: QuoteIntakeLastPoll | null;
  /** S256 / PR-245 — `true` when the daemon paused on a 401 (bearer
   * rotated). The Quote Intake settings panel surfaces the "re-paste
   * bearer" prompt when set. */
  auth_paused: boolean;
}

/** PUT body — `token` is optional; an empty / absent value leaves the
 * existing keychain entry untouched. Same posture as the SMTP password
 * input on the SMTP settings card. */
export interface QuoteIntakeConfigPutBody {
  enabled: boolean;
  base_url: string | null;
  poll_interval_secs: number | null;
  token: string | null;
}

export interface QuoteIntakeTestOutcome {
  outcome: "succeeded" | "failed";
  error_class?: string | null;
  error_detail?: string | null;
}

export async function getQuoteIntakeConfig(): Promise<QuoteIntakeConfigResponse> {
  return invoke<QuoteIntakeConfigResponse>("get_quote_intake_config");
}

export async function putQuoteIntakeConfig(
  body: QuoteIntakeConfigPutBody,
): Promise<QuoteIntakeConfigResponse> {
  return invoke<QuoteIntakeConfigResponse>("put_quote_intake_config", { body });
}

export async function testQuoteIntakeConnection(body: {
  base_url: string;
  token: string | null;
}): Promise<QuoteIntakeTestOutcome> {
  return invoke<QuoteIntakeTestOutcome>("test_quote_intake_connection", {
    body,
  });
}

/** Single row of the operator Quotes tab — mirrors the backend
 * `QuoteIntakeRow`. Lossy summary fields (contact / material /
 * quantity / notes) may be `null` if the daemon-side raw payload
 * didn't carry them. */
export interface QuoteIntakeRow {
  quote_id: string;
  invoice_id: string;
  received_at: string;
  intake_at: string;
  status_writeback_at: string | null;
  contact_name: string | null;
  contact_email: string | null;
  contact_company: string | null;
  material: string | null;
  quantity: string | null;
  notes: string | null;
  /** S255 / PR-244 — `null` while the operator has not picked up the
   * quote; `drf_<ULID>` once a draft has been minted. The list view
   * renders the pickup button when null and the "→ Draft" link when
   * populated. */
  picked_up_drf_id: string | null;
  /** S256 / PR-245 — closed-vocab intake state. `staged` rows are
   * pickable; `error` rows are malformed (show `intake_error` + the
   * retry/dismiss actions). S413 — the backend `list_quote_intake_rows`
   * query now filters TERMINAL states (`irrelevant` = operator-dismissed,
   * `refused` = S403 operator REFUSE-with-reason) out of the actionable
   * queue, so they never reach the SPA; only the two actionable states are
   * surfaced here. */
  intake_state: "staged" | "error";
  /** S256 / PR-245 — mapping-failure message on an `error` row. */
  intake_error: string | null;
  // ── S271 / PR-260 — auto-quoting projection columns ────────────────
  /** Customer email pushed by the storefront's auto-quoting pipeline
   * (separate repo). NULL on every row until the storefront-side PR
   * ships its `priced → accepted` writer. */
  customer_email: string | null;
  /** Closed-vocab material grade (matches the `quoting_materials.grade`
   * operator catalogue PK). Drives the local `stock_alert` recompute. */
  material_grade: string | null;
  /** Storefront-supplied integer quantity (the typed-column form of the
   * legacy `quantity` blob field above; the auto-quote engine reads
   * this one). */
  quantity_canonical: number | null;
  /** Total price the storefront engine computed at acceptance, in EUR. */
  total_price_eur: number | null;
  /** Quote validity expiry, as ISO `YYYY-MM-DD`. */
  valid_until: string | null;
  /** EVE addendum 2 snapshot — the material's `stock_status` at the
   * moment the quote transitioned `priced → accepted` storefront-side. */
  stock_status_at_accept: string | null;
  /** EVE addendum 2 stale-stock guard — TRUE iff the material has
   * downgraded since `stock_status_at_accept`. Sticky: only the
   * operator's REFRESH token (S272+) untriggers it. The SPA renders a
   * loud RED badge + a detail-view banner when TRUE. */
  stock_alert: boolean;
  // ── S272 / PR-261 — DEAL-saga projection ───────────────────────────
  /** ISO-8601 timestamp set by the DEAL saga's CAS. `null` until the
   * operator commits a DEAL; non-null hides the DEAL UI per row. */
  deal_issued_at: string | null;
  /** `so_<ULID>` placeholder minted by the DEAL saga. Surfaces the
   * post-deal "→ Sales Order" link affordance. */
  deal_sales_order_id: string | null;
  /** `wo_<ULID>` placeholder minted by the DEAL saga. */
  deal_work_order_id: string | null;
  /** S275 / PR-264 / F5 — `true` once a DEAL saga has run on this row
   * AND the saga's `material_commit` was `null` (the storefront pushed
   * `material_grade = NULL` or `quantity = NULL`/0). Surfaced as a
   * yellow chip on the row so the operator sees the silent skip
   * without combing the audit ledger. Computed in the SPA from the
   * dealQuote response (no separate column) — the QuotesList state
   * mirror flips this when the saga returns. */
  material_commit_skipped?: boolean;
}

export async function listQuoteIntake(): Promise<QuoteIntakeRow[]> {
  return invoke<QuoteIntakeRow[]>("list_quote_intake");
}

/** S256 / PR-245 — one live arrival (post-catch-up, still un-picked). */
export interface QuoteArrival {
  quote_id: string;
  intake_at: string;
}

/** S256 / PR-245 — polled notifications bundle feeding the sidebar/tab
 * badge AND the arrival toast. `unpicked_count` is DB truth (survives an
 * app restart); `live_arrivals` are the post-catch-up arrivals the toast
 * coalesces; `auth_paused` mirrors the config flag. */
export interface QuoteIntakeNotifications {
  unpicked_count: number;
  errored_count: number;
  live_ready: boolean;
  live_arrivals: QuoteArrival[];
  auth_paused: boolean;
}

export async function getQuoteIntakeNotifications(): Promise<QuoteIntakeNotifications> {
  return invoke<QuoteIntakeNotifications>("quote_intake_notifications");
}

/** S256 / PR-245 — re-parse an `error`-state quote's stored payload.
 * Resolves on 200 (flipped to `staged`); rejects with the backend error
 * text on 404 (not in error state) or 422 (still malformed). */
export async function retryParseQuoteIntake(
  quoteId: string,
): Promise<{ quote_id: string; state: string }> {
  return invoke("quote_intake_retry_parse", { quoteId });
}

/** S256 / PR-245 — dismiss a quote (mark `irrelevant`). */
export async function markQuoteIntakeIrrelevant(
  quoteId: string,
): Promise<{ quote_id: string; state: string }> {
  return invoke("quote_intake_mark_irrelevant", { quoteId });
}

/** S279 / PR-265 — one row of the `quote_pricing_jobs` SPA list. Read-only
 * operator view; the daemon is the only writer. */
export interface PricingJobRow {
  quote_id: string;
  /** Closed vocab: `fetched | extracting | pricing | rendering |
   * posting_back | posted | failed`. */
  state: string;
  fetched_at: string;
  updated_at: string;
  customer_email: string;
  customer_name: string;
  /** S401 — buyer's company, carried from the storefront quote. `null`
   * on legacy rows that pre-date the column (the operator panel renders
   * a placeholder); `""` when the buyer left the company field blank. */
  customer_company: string | null;
  material_grade: string;
  quantity: number;
  feature_graph_hash: string | null;
  total_price_eur: number | null;
  error_stage: string | null;
  error_reason: string | null;
  attempt_n: number;
  /** S290 / PR-271 — classifier verdict for Failed rows. Closed vocab:
   * `transient | permanent | unknown`. `null` on non-Failed rows AND on
   * legacy PROD_v2.27.[0-5] Failed rows that pre-date the classifier
   * (treated as `unknown` by the SPA badge — operator decides). */
  failure_kind: string | null;
}

interface PricingJobsResponse {
  jobs: PricingJobRow[];
}

/** S279 / PR-265 — list the pricing-pipeline jobs surface. */
export async function listQuotePricingJobs(): Promise<PricingJobRow[]> {
  const out = await invoke<PricingJobsResponse>("list_quote_pricing_jobs");
  return out.jobs ?? [];
}

/** S279 / PR-265 — retry a Failed pricing job. The daemon's next sweep
 * picks it up again at `Fetched`. Returns `{ quote_id, new_attempt_n }`. */
export async function retryQuotePricingJob(
  quoteId: string,
): Promise<{ quote_id: string; new_attempt_n: number }> {
  return invoke("retry_quote_pricing_job", { quoteId });
}

/** S391/F — delete a permanently-Failed pricing job. `DELETE
 * /api/quote-pricing-jobs/:quote_id`. The backend refuses (409) any row
 * not in `Failed` state — the SPA only offers Delete on Failed rows and
 * confirms first. The Tauri forward layer discards the 200 body (mirrors
 * `deleteQuotingMaterial`); the SPA refreshes the list on resolve. */
export async function deleteQuotePricingJob(quoteId: string): Promise<void> {
  await invoke("delete_quote_pricing_job", { quoteId });
}

/** S350 / PR-39 (U5) — success body of the operator material-grade
 * override. Mirrors `serve::PatchPricingJobMaterialResponse`. */
export interface MaterialEditOutcome {
  quote_id: string;
  old_grade: string;
  new_grade: string;
  /** The JobState the row was in when the operator applied the edit. */
  previous_state: string;
  new_attempt_n: number;
}

/** S350 / PR-39 (U5) — closed-vocab machine codes the SPA inline error
 * routes on. The backend returns `{ error, ... }`; the SPA parses the
 * wrapped error string to extract the code + status (same lossy parse
 * as `DealSagaError`). */
export type MaterialEditErrorCode =
  | "MaterialNotInCatalogue"
  | "JobNotEditable"
  | "EmptyMaterialGrade";

/** Typed wrapper carrying the parsed machine code + status so the panel
 * can pick the right inline copy without re-matching the raw text.
 * `availableCount` is populated only for `MaterialNotInCatalogue`. */
export class MaterialEditError extends Error {
  readonly code: MaterialEditErrorCode | "unknown";
  readonly status: number;
  readonly availableCount: number | null;

  constructor(
    code: MaterialEditErrorCode | "unknown",
    status: number,
    message: string,
    availableCount: number | null = null,
  ) {
    super(message);
    this.code = code;
    this.status = status;
    this.availableCount = availableCount;
    this.name = "MaterialEditError";
  }
}

/** S350 / PR-39 (U5) — apply an operator material-grade override.
 * `PATCH /api/quote-pricing-jobs/:quote_id`. On 400/409 the promise
 * rejects with a `MaterialEditError` carrying the typed `code` so the
 * panel can branch (catalogue-miss under the select vs terminal-state
 * refusal). On success the row is reset to Fetched (re-pricing) and the
 * caller refreshes from the detail endpoint. */
export async function editQuotePricingJobMaterial(
  quoteId: string,
  materialGrade: string,
): Promise<MaterialEditOutcome> {
  try {
    return await invoke<MaterialEditOutcome>("edit_quote_pricing_job_material", {
      quoteId,
      materialGrade,
    });
  } catch (e) {
    throw parseMaterialEditError(e);
  }
}

/** S350 / PR-39 (U5) — lossy parse of `forward_patch`'s wrapped non-2xx
 * string (`backend returned 400 ...: {"error":"...","available_count":N}`)
 * into a typed `MaterialEditError`. Exported for the unit test; any
 * parse failure falls through to an `unknown`-coded error carrying the
 * raw text. */
export function parseMaterialEditError(e: unknown): MaterialEditError {
  if (e instanceof MaterialEditError) return e;
  const raw = e instanceof Error ? e.message : String(e);
  const statusMatch = raw.match(/backend returned (\d{3})/);
  const status = statusMatch ? Number(statusMatch[1]) : 0;
  const bodyMatch = raw.match(/:\s*(\{.*\})\s*$/);
  if (bodyMatch) {
    try {
      const parsed = JSON.parse(bodyMatch[1]) as {
        error?: string;
        available_count?: number;
        message?: string;
      };
      const code = (parsed.error ?? "unknown") as MaterialEditErrorCode | "unknown";
      const availableCount =
        typeof parsed.available_count === "number" ? parsed.available_count : null;
      return new MaterialEditError(code, status, parsed.message ?? raw, availableCount);
    } catch {
      // Fall through to unknown.
    }
  }
  return new MaterialEditError("unknown", status, raw);
}

// S416 — the operator accept-on-behalf API (S354 / PR-42 / U16:
// `acceptQuotePricingJob` + `AcceptQuoteRequest` / `AcceptQuoteOutcome` /
// `AcceptQuoteError` / `parseAcceptQuoteError`) was removed. The customer
// accepts via the Accept button in their quote e-mail; an operator-side
// Accept was redundant and bypassed the customer.

/** S349 / PR-40 (U1) — the priced breakdown sub-object on a job detail.
 * Mirrors `aberp_quote_engine::QuoteBreakdown`. Every field is optional
 * on the wire so a future engine-schema change can't break the panel
 * render — the detail panel only shows the fields it recognises. */
export interface PricingBreakdownView {
  material_cost?: number;
  /** S418 — the machining line. Wire key stays `labor_cost` (the
   * engine's serde rename keeps the persisted blob stable); the SPA
   * labels it "Megmunkálás / Machining". */
  labor_cost?: number;
  /** S418 — amortised one-time CAD-CAM design cost line. */
  cad_cam_cost?: number;
  setup_cost?: number;
  /** T5 / ADR-0097 Part 2 — additive machining-tolerance cost line (in-process
   * gauging + CMM + scrap/rework + slower-feed finishing + tightest-band
   * grinding adder). The engine omits the key when zero
   * (`skip_serializing_if`), so it surfaces only when a tighter spec/callout +
   * seeded rates make it > 0. */
  tolerance_cost?: number;
  overhead?: number;
  margin?: number;
  total_price?: number;
  machining_minutes?: number;
  inspection_minutes?: number;
  route_to_5_axis?: boolean;
  engine_version?: string;
  reasoning_log?: string[];
}

/** S349 / PR-40 (U1) — the extracted FeatureGraph sub-object on a job
 * detail. Mirrors `aberp_quote_engine::FeatureGraph`. Optional fields
 * for the same forward-compat reason as `PricingBreakdownView`. */
export interface FeatureGraphView {
  _schema_version?: number;
  bounding_box_mm?: [number, number, number];
  volume_mm3?: number;
  /** S418 schema v2 — total surface area (mm²), drives finishing time. */
  surface_area_mm2?: number;
  material_grade?: string;
  features?: Array<{
    feature_type: string;
    count: number;
    representative_size_mm: number;
  }>;
  requires_5_axis?: boolean;
  thin_wall_present?: boolean;
}

/** S349 / PR-40 (U1) — full detail for one pricing job. Superset of
 * `PricingJobRow` with the artifact fields the list omits. Mirrors
 * `serve::PricingJobDetailView`. */
export interface PricingJobDetail extends PricingJobRow {
  /** Customer-uploaded CAD filename. The server fs path is not exposed. */
  cad_filename: string;
  /** Parsed pricing breakdown, or `null` before the row reached Pricing
   * (also `null` on a corrupt column — the panel shows a placeholder
   * keyed on the current state in both cases). */
  breakdown: PricingBreakdownView | null;
  /** Parsed FeatureGraph, or `null` before Extracting completed. */
  feature_graph: FeatureGraphView | null;
  /** Whether a rendered PDF exists for this row. No download route in
   * v1 — the panel renders a presence chip. */
  pdf_available: boolean;
  valid_until_iso: string | null;
  /** Always `"EUR"` in v1 (storefront + engine are EUR-denominated). */
  currency: string;
  /** S427 — engine-computed lead time in days, or `null` before the
   * row has been priced. */
  lead_time_days: number | null;
  /** S427 — operator lead-time override in days, or `null` when no
   * override is set. Effective lead-time = override ?? computed. */
  lead_time_override_days: number | null;
  /** S428 — buyer partner whose customer_type drives the margin profile. */
  buyer_partner_id: string | null;
  /** S428 — operator margin markup override (fraction, e.g. 0.30), or
   * `null` when the profile/global default applies. */
  margin_override_pct: number | null;
  /** S428 — `true` when the priced margin is below the effective floor
   * (red banner + DEAL is blocked). */
  margin_below_floor: boolean;
  /** S428 — the effective floor (fraction) the margin was measured
   * against, or `null` on the global path / pre-pricing. */
  margin_floor_pct: number | null;
  /** S2 / ADR-0094 Gap 1 — operator stock-form selection. `stock_form` is
   * the discriminant ('round_bar'|'tube'), or `null` when unset (the inert
   * rectangular-block default). Dims (mm) carry the chosen variant: round
   * bar uses (`stock_od_mm` = diameter, `stock_length_mm`); tube uses all
   * three. The intake control seeds from these and POSTs changes back. */
  stock_form: string | null;
  stock_od_mm: number | null;
  stock_id_mm: number | null;
  stock_length_mm: number | null;
  /** S6 / ADR-0094 Gap 3 — operator gear ops as the engine `GearOp[]` JSON
   * array string, or `null`/empty when no gears (the inert default). The
   * intake control parses this to seed its rows and POSTs changes back. */
  gear_ops_json: string | null;
  /** T5 / ADR-0097 Part 2 — operator per-job tolerance. `tolerance_class` is
   * the resolved overall band db-string (denormalised, for display), or `null`
   * when unset. `tolerance_spec_json` is the structured `{ overall,
   * critical_features }` blob the editor seeds from. `tolerance_manual_review`
   * raises the per-drawing (GD&T) banner. */
  tolerance_class: string | null;
  tolerance_spec_json: string | null;
  tolerance_manual_review: boolean | null;
}

/** S349 / PR-40 (U1) — fetch the full detail for one pricing job.
 * Throws (rejected promise) on 404 / backend error; the panel renders
 * the message inline. */
export async function getQuotePricingJob(
  quoteId: string,
): Promise<PricingJobDetail> {
  return invoke<PricingJobDetail>("get_quote_pricing_job", { quoteId });
}

/** S352 / PR-41 — download the rendered quote PDF as a `Blob` for the
 * detail panel's View/Download buttons. The backend Tauri command
 * (`download_quote_pricing_job_pdf`) wraps the loopback
 * `GET /api/quote-pricing-jobs/<id>/pdf` route which streams
 * `application/pdf` bytes from the on-disk `priced.pdf`. The bytes
 * cross the Tauri boundary as a `Vec<u8>` (Tauri's default
 * `Array<number>`), re-wrapped here into a `Uint8Array` for the `Blob`.
 *
 * The Bearer is injected by the command seam — never in the URL. The
 * caller uses `URL.createObjectURL` + `window.open` (View) or a
 * synthetic `<a download>` click (Download), revoking the blob URL
 * after use. A 404 (`PdfNotRendered` / `PdfFileMissing` / missing row)
 * rejects with the backend message; the panel renders it inline. */
export async function downloadQuotePricingJobPdf(
  quoteId: string,
): Promise<Blob> {
  const bytes = await invoke<number[]>("download_quote_pricing_job_pdf", {
    quoteId,
  });
  return new Blob([new Uint8Array(bytes)], { type: "application/pdf" });
}

/** S349 / PR-40 (U1) — paginated per-row audit trail. `events` are
 * newest-first; `total` is the full quote-scoped count. Mirrors
 * `serve::PricingJobAuditResponse`. */
export interface PricingJobAuditPage {
  events: AuditEntryView[];
  total: number;
  limit: number;
  offset: number;
}

/** S349 / PR-40 (U1) — fetch a page of the per-row audit trail. */
export async function getQuotePricingJobAudit(
  quoteId: string,
  limit?: number,
  offset?: number,
): Promise<PricingJobAuditPage> {
  return invoke<PricingJobAuditPage>("get_quote_pricing_job_audit", {
    quoteId,
    limit,
    offset,
  });
}

/** S282 / PR-267 — pricing-pipeline daemon status. Read-only mirror of
 * the boot-time Python-venv resolution outcome. Drives the SPA empty-
 * state copy on `PricingJobsList` so an operator never wonders why the
 * pipeline appears silent — the SPA tells them either:
 *   - the daemon is active and polling every Ns; or
 *   - the venv isn't present (RED card with provisioning hint); or
 *   - the venv resolved but daemon spawn errored (AMBER card). */
export interface PipelinePythonStatus {
  /** Closed vocab: `env_override | project_venv | alt_venv |
   * system_python | not_resolved`. Empty string on the default-handle
   * snapshot before boot recorded a value (shouldn't happen in
   * practice — boot writes BEFORE the SPA serves a request). */
  resolution_kind: string;
  /** Absolute path of the resolved interpreter, or `null` when
   * `resolution_kind === "not_resolved"`. */
  resolved_path: string | null;
  /** Did the resolver re-check `python -c "import aberp_cad_extract"`?
   * Always `true` for the three auto-discovery arms; trusted-but-
   * unverified for `env_override`; `false` for `not_resolved`. */
  module_importable: boolean;
  /** On `not_resolved`, the canonical path the operator should aim
   * for — verbatim into the RED card so they can copy/paste it. */
  canonical_path: string | null;
  /** On a resolved spawn, the daemon's configured poll cadence in
   * seconds. `null` on `not_resolved`. */
  poll_cadence_secs: number | null;
  /** Did `tokio::spawn` actually fire? Lets the SPA distinguish
   * RED (`resolved=false → daemon_spawned=false`) from AMBER
   * (`resolved=true → daemon_spawned=false`, e.g. construction error). */
  daemon_spawned: boolean;
  /** S286 / PR-268 — count of `quote.pricing_daemon_panicked` audit rows
   * in the last 10 minutes. The supervisor in `quote_pricing_pipeline.rs`
   * catches Rust-side panics and emits one of these per recovery; if any
   * fired in the window the SPA shows an AMBER banner directing the
   * operator to the audit ledger. `0` is the steady-state. */
  recent_panic_count: number;
  /** RFC-3339 wall-clock of the most recent daemon-panic audit row, or
   * `null` when no panics have fired in the window. */
  last_panic_at: string | null;
  /** S286 / PR-268 — when the operator manually moved the canonical venv
   * to a `.venv.disabled-*`-suffixed sibling (e.g. Ervin's
   * `mv .venv .venv.disabled-pending-hotfix` after the PROD_v2.27.2
   * crash), this carries the absolute path of that sibling so the SPA
   * can render a distinct "disabled by operator" hint instead of the
   * generic "venv missing" RED card. `null` when no such sibling exists.
   * Set ONLY on `resolution_kind === "not_resolved"`; resolved daemons
   * see `null` even if a stale `.venv.disabled-*` is alongside. */
  operator_disabled_path: string | null;
}

/** S282 / PR-267 — fetch the pricing-pipeline daemon status. */
export async function fetchQuotePipelineStatus(): Promise<PipelinePythonStatus> {
  return invoke("quote_pipeline_status");
}

/** S307 / PR-276 — email-outbox poll daemon status (ADR-0009). The
 * daemon polls the storefront's `/api/internal/email-queue` and delivers
 * via ABERP's local SMTP; this snapshot drives the SPA panel above the
 * email-relay queue inspector. Hydrated by the `email_outbox_status`
 * Tauri command which forwards to `GET /api/quote-pipeline/email-outbox/status`. */
export interface EmailOutboxDaemonStatus {
  /** True iff the daemon was spawned (kill switch + dev-mode both off).
   * Lets the SPA distinguish "polling, nothing in queue" (GREEN) from
   * "daemon disabled by operator" (AMBER). */
  spawned: boolean;
  /** Cadence the daemon is using this boot (seconds). */
  poll_interval_secs: number;
  /** ISO-8601 UTC of the last completed cycle (success OR error path).
   * `null` until the first cycle completes. */
  last_poll_ts: string | null;
  /** The `?since=<iso>` cursor the daemon currently sends. `null`
   * before the first non-empty fetch. */
  last_seen_iso: string | null;
  /** Number of entries the daemon is currently mid-claim/send on.
   * Single-flight per cycle so this is 0 or 1. */
  entries_in_progress: number;
  /** Lifetime cycle counter since boot. */
  total_cycles_since_boot: number;
  /** Lifetime entries-fetched counter since boot. */
  total_fetched_since_boot: number;
  /** Lifetime entries-sent counter since boot. */
  total_sent_since_boot: number;
  /** Lifetime entries-failed counter since boot. */
  total_failed_since_boot: number;
  /** ISO-8601 UTC of the last error (HTTP / SMTP / writeback). */
  last_error_ts: string | null;
  /** Scrubbed-of-secrets last error string. */
  last_error_detail: string | null;
  /** Supervisor-counted Rust-side panics. */
  recent_panic_count: number;
  last_panic_ts: string | null;
  last_panic_msg: string | null;
}

export async function fetchEmailOutboxStatus(): Promise<EmailOutboxDaemonStatus> {
  return invoke("email_outbox_status");
}

/** S281 / PR-266 — one row of the email-relay queue (ADR-0007). Read-only
 * operator inspector projection — the drain daemon is the only writer. */
export interface EmailRelayQueueRow {
  id: string;
  created_at: string;
  submitter: string;
  subject: string;
  /** Closed vocab: `queued | sending | sent | failed`. */
  state: string;
  attempt_n: number;
  last_error: string | null;
  sent_at: string | null;
  recipient_hash: string;
  byte_size: number;
  attachments_dir: string | null;
  has_html: boolean;
  to_count: number;
}

interface EmailRelayQueueResponse {
  rows: EmailRelayQueueRow[];
}

/** S281 / PR-266 — list email-relay queue rows. Optional state filter +
 * limit (backend caps at 500). */
export async function listEmailRelayQueue(
  opts: { state?: string; limit?: number } = {},
): Promise<EmailRelayQueueResponse> {
  return invoke<EmailRelayQueueResponse>("list_email_relay_queue", {
    stateFilter: opts.state,
    limit: opts.limit,
  });
}

/** S281 / PR-266 — read one email-relay queue row by id. Carries the
 * subject + body preview + attachment + counts for operator triage. */
export interface EmailRelayQueueRowDetail extends EmailRelayQueueRow {
  cc_count: number;
  body_text_preview: string;
}

export async function getEmailRelayRow(
  rowId: string,
): Promise<EmailRelayQueueRowDetail> {
  return invoke<EmailRelayQueueRowDetail>("get_email_relay_row", { rowId });
}

/** S255 / PR-244 — outcome of POST `/api/quotes/{quote_id}/pickup-as-draft`.
 * The SPA navigates to `#/invoices` after pickup; `partner_created`
 * drives the optional ConfirmActionModal warning copy (and is shown
 * inline on the row label once the list refreshes). */
export interface PickupQuoteOutcome {
  drf_id: string;
  partner_id: string;
  partner_created: boolean;
  /** `true` iff the call short-circuited the idempotency walk — the
   * quote was already picked up and the prior draft still exists. */
  was_existing: boolean;
}

export async function pickupQuoteAsDraft(quoteId: string): Promise<PickupQuoteOutcome> {
  return invoke<PickupQuoteOutcome>("pickup_quote_as_draft", { quoteId });
}

/** S275 / PR-264 / F1 — closed-vocab tag for what `qty` means on a
 * material commit. Mirrors `aberp::material_inventory::QtyUnitKind`.
 * Until the units → mm³ → kg conversion lands engine-side, every
 * commit is `"units"` (the storefront's part count). The `"kg"` arm
 * reserves the forward-compatible name. */
export type QtyUnitKind = "units" | "kg";

/** S273 / PR-262 — successful material-commit outcome returned on the
 * DEAL saga's 200 body when the row carried `material_grade` +
 * `quantity`. `null` on pre-storefront rows where the saga silently
 * skipped the material branch (F5 — surfaced as a yellow chip). */
export interface MaterialCommitOutcome {
  reservation_id: string;
  material_grade: string;
  qty: number;
  /** S275 / PR-264 / F1 — what `qty` means on this commit. */
  qty_unit_kind: QtyUnitKind;
  balance_after: {
    on_hand_qty: number;
    reserved_qty: number;
    committed_qty: number;
    consumed_qty: number;
    available_qty: number;
    material_grade: string;
    tenant_id: string;
    unit_of_measure: string;
    last_updated: string;
  };
}

/** S272 / PR-261 — DEAL saga outcome (ADR-0067).
 * `so_<ULID>` + `wo_<ULID>` are placeholders the future SO + WO
 * modules will adopt; for this PR they live only in the audit ledger.
 * `refresh_acknowledged` is `true` iff the saga consumed an EVE-
 * addendum-2 REFRESH token (the row had `stock_alert = TRUE`). */
export interface DealSagaOutcome {
  sales_order_id: string;
  work_order_id: string;
  deal_issued_at: string;
  refresh_acknowledged: boolean;
  /** S273 / PR-262 — material-commit outcome (`null` when the row
   * carried no `material_grade`/`quantity` and the saga skipped the
   * material branch). The SPA chip surfaces the skip per S275 / F5. */
  material_commit: MaterialCommitOutcome | null;
}

/** Closed-vocab machine codes the SPA's 409 toast routes on. The
 * backend returns `{code, message}` in the 409 body; the SPA parses
 * the wrapped error string to extract the code. Any other code (or a
 * parse failure) falls through to a generic operator-readable copy. */
export type DealSagaErrorCode =
  | "stock_alert_refresh_required"
  | "deal_token_mismatch"
  | "deal_already_issued"
  | "not_actionable"
  | "not_staged"
  | "insufficient_material"
  | "quote_expired";

/** Typed wrapper carrying the parsed machine code so the SPA toast
 * can pick the right copy without substring matches on the raw error
 * text. */
export class DealSagaError extends Error {
  readonly code: DealSagaErrorCode | "unknown";
  readonly status: number;

  constructor(code: DealSagaErrorCode | "unknown", status: number, message: string) {
    super(message);
    this.code = code;
    this.status = status;
    this.name = "DealSagaError";
  }
}

/** S272 / PR-261 — submit a DEAL. The bilingual gate is operator-
 * facing; the server-side gate (this call) is defense-in-depth per
 * [[trust-code-not-operator]]. On 409, the returned promise rejects
 * with a `DealSagaError` carrying the typed `code` so the caller can
 * branch on it for the toast copy. */
export async function dealQuote(
  quoteId: string,
  body: { deal_token: string; refresh_ack: string | null },
): Promise<DealSagaOutcome> {
  try {
    return await invoke<DealSagaOutcome>("quote_intake_deal", {
      quoteId,
      body,
    });
  } catch (e) {
    // `forward_post` wraps non-2xx as a string of the form
    // `backend returned 409 ...: {"code":"...","message":"..."}`.
    // Parse it lossy: any failure falls through to an `unknown`
    // typed error.
    const raw = e instanceof Error ? e.message : String(e);
    const status = raw.match(/backend returned (\d{3})/);
    const statusCode = status ? Number(status[1]) : 0;
    const bodyMatch = raw.match(/:\s*(\{.*\})\s*$/);
    if (bodyMatch) {
      try {
        const parsed = JSON.parse(bodyMatch[1]) as { code?: string; message?: string };
        const code = (parsed.code ?? "unknown") as DealSagaErrorCode | "unknown";
        throw new DealSagaError(code, statusCode, parsed.message ?? raw);
      } catch (parseErr) {
        if (parseErr instanceof DealSagaError) throw parseErr;
        // Fall through to unknown.
      }
    }
    throw new DealSagaError("unknown", statusCode, raw);
  }
}

// ── S403 — operator REFUSE-with-reason ──────────────────────────────

/** 200 body of a successful refusal. `customer_email_notified` is true
 * when the bilingual customer e-mail was queued; `storefront_synced` is
 * true when the `rejected` status reached the customer portal (a false
 * value is non-fatal — the refusal + e-mail are committed regardless). */
export interface RefuseQuoteOutcome {
  refused_at: string;
  customer_email_notified: boolean;
  storefront_synced: boolean;
}

/** Machine codes the refuse route emits. `invalid_reason` is the 400
 * (missing / short / unsafe reason — server-side gate); the rest mirror
 * the DEAL saga's 404/409 codes. */
export type RefuseQuoteErrorCode =
  | "invalid_reason"
  | "not_staged"
  | "not_actionable"
  | "deal_already_issued";

/** Typed wrapper carrying the parsed machine code + operator-readable
 * message so the SPA modal can render the failure inline. */
export class RefuseQuoteError extends Error {
  readonly code: RefuseQuoteErrorCode | "unknown";
  readonly status: number;

  constructor(code: RefuseQuoteErrorCode | "unknown", status: number, message: string) {
    super(message);
    this.code = code;
    this.status = status;
    this.name = "RefuseQuoteError";
  }
}

/** S403 — submit an operator refusal. The bilingual reason is the
 * operator's free text; the server-side validation (this call) is the
 * source of truth per [[trust-code-not-operator]]. On 4xx the returned
 * promise rejects with a `RefuseQuoteError` carrying the typed `code`. */
export async function refuseQuote(
  quoteId: string,
  body: { reason: string },
): Promise<RefuseQuoteOutcome> {
  try {
    return await invoke<RefuseQuoteOutcome>("quote_intake_refuse", {
      quoteId,
      body,
    });
  } catch (e) {
    // `forward_post` wraps non-2xx as `backend returned <status> ...:
    // {"code":"...","message":"..."}`. Parse lossy; any failure falls
    // through to an `unknown` typed error.
    const raw = e instanceof Error ? e.message : String(e);
    const status = raw.match(/backend returned (\d{3})/);
    const statusCode = status ? Number(status[1]) : 0;
    const bodyMatch = raw.match(/:\s*(\{.*\})\s*$/);
    if (bodyMatch) {
      try {
        const parsed = JSON.parse(bodyMatch[1]) as { code?: string; message?: string };
        const code = (parsed.code ?? "unknown") as RefuseQuoteErrorCode | "unknown";
        throw new RefuseQuoteError(code, statusCode, parsed.message ?? raw);
      } catch (parseErr) {
        if (parseErr instanceof RefuseQuoteError) throw parseErr;
        // Fall through to unknown.
      }
    }
    throw new RefuseQuoteError("unknown", statusCode, raw);
  }
}

// ── S225 / PR-221 — Financial statistics dashboard ──────────────────

/** One per-currency aggregate (HUF cents-equivalent, EUR cents).
 * Mirrors `aberp::reports::AmountAggregate`. Minor-unit semantics
 * inherit the closed-vocab Currency rule: HUF = whole forints,
 * EUR = cents. */
export interface AmountAggregate {
  gross_minor: number;
  net_minor: number;
  vat_minor: number;
  count: number;
}

/** Parallel HUF + EUR aggregates. The dashboard renders the two side-
 * by-side; either may be zero. */
export interface CurrencyAggregate {
  huf: AmountAggregate;
  eur: AmountAggregate;
}

/** Parallel HUF + EUR amounts (no count/net/vat split). */
export interface CurrencyPair {
  huf_minor: number;
  eur_minor: number;
}

/** S262 / PR-251 — currency split of native outgoing revenue, made
 * comparable by converting the EUR portion to HUF at each invoice's
 * snapshot MNB rate (`eur_as_huf_minor`). The dashboard renders
 * `huf_minor` + `eur_as_huf_minor` as one stacked bar; `eur_native_minor`
 * is shown for disclosure. Issued basis (see backend `CurrencySplitPanel`
 * for the EUR-storno caveat). */
export interface CurrencySplitPanel {
  huf_minor: number;
  huf_count: number;
  eur_native_minor: number;
  eur_count: number;
  eur_as_huf_minor: number;
}

/** AR / AP aging buckets in days-overdue. `current` = not yet due. */
export interface AgingPanel {
  current: AmountAggregate;
  days_1_30: AmountAggregate;
  days_31_60: AmountAggregate;
  days_61_90: AmountAggregate;
  days_90_plus: AmountAggregate;
}

/** Days Sales Outstanding (DSO) — avg(paid - issued). `null` when
 * sample size is zero. */
export interface DsoPanel {
  huf_days: number | null;
  eur_days: number | null;
  huf_sample_size: number;
  eur_sample_size: number;
}

/** Forward cashflow projection — gross of not-yet-overdue receivables
 * due within the next N days. */
export interface CashflowPanel {
  next_30: CurrencyPair;
  next_60: CurrencyPair;
  next_90: CurrencyPair;
}

export interface VatRateBreakdownEntry {
  rate_basis_points: number;
  currency: string;
  net_minor: number;
  vat_minor: number;
}

export interface TopEntry {
  label: string;
  currency: string;
  gross_minor: number;
  count: number;
}

export interface HygienePanel {
  outgoing_rejected_count: number;
  outgoing_abandoned_count: number;
  outgoing_pending_count: number;
  restored_no_partner_count: number;
  /** Both past-deadline counters EXCLUDE invoices with a missing or
   * unreadable `payment_deadline` — not by a special rule of their own,
   * but because such an invoice is classified SETTLED and never enters
   * outstanding at all (`reports::aging_placement`). It is absent from
   * the receivables / payables totals and every aging bucket too, which
   * is why the aging drill-downs and the hygiene drill-downs now BOTH
   * exclude deadline-less rows. Load-bearing on the AP side, where
   * NAV-synced payables carry no deadline at all. Disclosed via
   * `LedgerDiagnostics.aging_settled_undated_*`. */
  outstanding_past_deadline_count: number;
  payable_past_deadline_count: number;
  storno_chain_count: number;
  modification_chain_count: number;
}

export interface DeltaSet {
  period_label: string;
  revenue: CurrencyAggregate;
  expenses: CurrencyAggregate;
  revenue_pct_huf: number | null;
  revenue_pct_eur: number | null;
  expenses_pct_huf: number | null;
  expenses_pct_eur: number | null;
}

export interface PeriodDeltas {
  mom: DeltaSet | null;
  yoy: DeltaSet | null;
}

export interface AnnualRunningPanel {
  year: number;
  revenue: CurrencyAggregate;
}

export interface PeriodMeta {
  kind: string;
  label: string;
  from: string | null;
  to: string | null;
  date_basis: string;
  today: string;
}

export interface FinancialReport {
  period: PeriodMeta;
  revenue: CurrencyAggregate;
  expenses: CurrencyAggregate;
  gross_profit: CurrencyPair;
  vat_collected: CurrencyAggregate;
  vat_paid: CurrencyAggregate;
  vat_to_pay: CurrencyPair;
  receivables: CurrencyAggregate;
  payables: CurrencyAggregate;
  currency_split: CurrencySplitPanel;
  receivables_aging: AgingPanel;
  payables_aging: AgingPanel;
  dso_days: DsoPanel;
  cashflow_forward: CashflowPanel;
  vat_breakdown_outgoing: VatRateBreakdownEntry[];
  top_customers: TopEntry[];
  top_vendors: TopEntry[];
  hygiene: HygienePanel;
  deltas: PeriodDeltas;
  annual_running: AnnualRunningPanel;
  deferred_notes: string[];
  ledger_diagnostics: LedgerDiagnostics;
}

/** Integrity signal for one run of the aggregator. `unparseable_entries >
 * 0` means the backend's audit-ledger walk hit entries whose payload it
 * could not decode; those entries are reflected in NO figure above, so the
 * whole snapshot must be presented as possibly-incomplete rather than
 * authoritative. Zero on every healthy report.
 *
 * `unparseable_entry_ids` is capped backend-side (50); the count is exact,
 * so `unparseable_entries > unparseable_entry_ids.length` means "and
 * more". */
export interface LedgerDiagnostics {
  unparseable_entries: number;
  unparseable_entry_ids: string[];
  /** Invoices (AR or AP) whose `payment_deadline` was missing or
   * unreadable. These are treated as SETTLED legacy imports and excluded
   * from outstanding entirely — absent from the receivables / payables
   * totals, from every aging bucket, and from the past-deadline counters.
   *
   * The count exists because that is an assumption about money: a
   * genuinely unpaid deadline-less invoice leaves the books by the same
   * rule. The backend also emits an aggregate `warn!` naming the count
   * and amount. */
  aging_settled_undated: number;
  /** Machine-readable only. The dashboard does NOT render this list:
   * NAV-synced payables have no deadline at all, so on a real book it
   * would be a permanent wall of ids. Kept for support/debugging. */
  aging_settled_undated_invoice_ids: string[];
  /** Per-side split of `aging_settled_undated`, so each aging panel can
   * footnote its own excluded rows without double-reporting the total. */
  aging_settled_undated_receivables: number;
  aging_settled_undated_payables: number;
}

/** Fetch the financial-statistics snapshot for the given period +
 * date basis. All args optional — backend defaults to current month +
 * `teljesites` (delivery-date) basis when empty. `topN` (S262 / PR-251)
 * sizes the top-customers / top-vendors lists; the backend defaults to 10
 * and clamps to `1..=50`. */
export async function getFinancialReport(
  period?: string,
  dateBasis?: string,
  topN?: number,
): Promise<FinancialReport> {
  return invoke<FinancialReport>("get_financial_report", {
    period: period ?? null,
    dateBasis: dateBasis ?? null,
    topN: topN ?? null,
  });
}

// ── S235 / PR-231 — Workshop / Műhely operator dashboard ───────────────
//
// One endpoint returns every count tile in one bundle. The SPA polls
// it every ~10s; each tile is a slice of the response. See
// `Workshop.svelte` for the render.

export interface WorkOrderStateCounts {
  created: number;
  released: number;
  in_progress: number;
  completed: number;
  on_hold: number;
  cancelled: number;
}

export interface QaStateCounts {
  pending: number;
  passed: number;
  failed: number;
  reworking: number;
  disposed: number;
}

export interface DispatchStateCounts {
  drafted: number;
  shipped: number;
  cancelled: number;
}

export interface DispatchPanel {
  by_state: DispatchStateCounts;
  eligible_work_orders: number;
  shipped_today: number;
}

export interface LowStockCount {
  count: number;
}

export interface TodayPanel {
  date: string;
  issued_count_huf: number;
  issued_count_eur: number;
  gross_revenue_huf_minor: number;
  gross_revenue_eur_minor: number;
}

export interface RecentActivityEntry {
  id: string;
  kind: string;
  at_iso8601: string;
  seq: number;
}

/** Closed-vocab adapter health, mirrored from the Rust
 *  `AdapterHealth` enum via `serve::adapter_health_status`. Drives
 *  `adapterDotClass` + chip rendering in `Workshop.svelte`. A future
 *  variant (e.g. `"maintenance"`) needs widening here AND in the
 *  Rust mapper at the same time — the helper signature catches drift
 *  at TS compile time. */
export type AdapterStatus =
  | "healthy"
  | "degraded"
  | "unhealthy"
  | "starting"
  | "stopped";

/** S258 / PR-247 — one adapter health transition from the audit ledger,
 *  surfaced to the wall-TV SPA so it can drive the alert chime: the
 *  `seq` is the boot-grace high-water-mark, `at_iso8601` the flapping
 *  debounce clock. The red pulse itself reads live `AdapterStatusSnapshot
 *  .status`, not this — a page reload recovers alert state from here. */
export interface AdapterTransitionEntry {
  adapter_id: string;
  /** Closed-vocab health string the adapter left. */
  from_state: string;
  /** Closed-vocab health string the adapter entered. */
  to_state: string;
  at_iso8601: string;
  seq: number;
}

export interface AdapterStatusSnapshot {
  name: string;
  status: AdapterStatus;
  kind: string;
  /** Empty string when the adapter declines a TCP endpoint (e.g. a
   *  polled HTTP client). The SPA suppresses the `host:port` line in
   *  that case. */
  host: string;
  /** 0 when the adapter declines a TCP endpoint. */
  port: number;
}

// S246 / PR-239 — wall-TV density rows. Each tile that previously
// surfaced only an aggregate count now also lists the underlying
// items. Field naming on the parent payload uses the `_rows` suffix
// where the count-shaped field already owned the plural slot
// (`work_orders`, `low_stock_products`); on tiles with no naming
// collision (`pending_qa`, `eligible_dispatch`, `pending_dispatch`,
// `today_invoice`) the suffix is dropped from the brief's draft
// names — every parent-level field reads `_rows` to keep the wire
// shape consistent. Mirrors `serve.rs::WorkshopDashboard`.
export interface WorkOrderRow {
  wo_id: string;
  wo_number: string;
  product_name: string;
  /** snake_case `WorkOrderState` — the SPA's existing chip mapping
   * matches on these strings. */
  state:
    | "created"
    | "released"
    | "in_progress"
    | "completed"
    | "cancelled"
    | "on_hold";
  /** RFC3339 — newest non-NULL transition timestamp; `created_at`
   *  floor. Render via `fmtRelativeTime`. */
  touched_at_iso8601: string;
  /** Decimal-as-string. */
  qty_target: string;
}

export interface LowStockItemRow {
  product_id: string;
  name: string;
  stock_qty: string;
  min_stock: string;
  bin_location: string;
}

export interface PendingQaRow {
  qa_id: string;
  wo_id: string;
  wo_number: string;
  routing_op_id: string;
  op_name: string;
  created_at_iso8601: string;
}

export interface EligibleDispatchRow {
  wo_id: string;
  wo_number: string;
  product_name: string;
  qty_target: string;
  completed_at_iso8601: string;
}

export interface PendingDispatchRow {
  dsp_id: string;
  wo_id: string;
  wo_number: string;
  partner_name: string;
  created_at_iso8601: string;
}

export interface TodayInvoiceRow {
  invoice_id: string;
  sequence_number: number;
  fiscal_year: number;
  currency: "HUF" | "EUR";
  /** Same `total_gross` semantics as the InvoiceList row — null when
   *  the row has no lines yet. */
  total_gross_minor: number | null;
  buyer_name: string;
  issue_date: string;
}

export interface WorkshopDashboard {
  work_orders: WorkOrderStateCounts;
  low_stock_products: LowStockCount;
  qa: QaStateCounts;
  dispatch: DispatchPanel;
  today: TodayPanel;
  recent_activity: RecentActivityEntry[];
  adapters: AdapterStatusSnapshot[];
  /** S258 / PR-247 — recent adapter health transitions, newest-first.
   *  Optional on the wire: a mid-upgrade backend (pre-v2.15.1) omits it;
   *  `getWorkshopDashboard` normalises a missing/non-array value to `[]`. */
  adapter_transitions?: AdapterTransitionEntry[];
  snapshot_at_iso8601: string;
  // S246 / PR-239 — density rows below each aggregate tile.
  // PR-242 / S250 finding 5 — every new field is OPTIONAL on the wire
  // so a mid-upgrade backend (pre-v2.10.1) that omits these keys does
  // NOT crash the entire Workshop page with `Cannot read properties of
  // undefined (reading 'length')`. `getWorkshopDashboard` normalises
  // missing keys to `[]` / `0` at the API boundary; use-site `?? []`
  // guards remain as defense-in-depth.
  work_order_rows?: WorkOrderRow[];
  low_stock_rows?: LowStockItemRow[];
  pending_qa_rows?: PendingQaRow[];
  eligible_dispatch_rows?: EligibleDispatchRow[];
  pending_dispatch_rows?: PendingDispatchRow[];
  today_invoice_rows?: TodayInvoiceRow[];
  /** Untruncated count of issued-today invoices. The SPA renders a
   *  "+N more" footer when this exceeds `today_invoice_rows.length`. */
  today_invoice_total?: number;
}

/** Fetch the Workshop dashboard bundle. No params — the whole tile
 * grid renders off one response. The SPA polls this on a 10s default
 * cadence (overridable via the `VITE_WORKSHOP_POLL_MS` env var, read
 * inside `Workshop.svelte`).
 *
 * S238 / PR-232 — when the Workshop demo-mode flag is on (5-tap
 * gesture on the page H2 sets it via `workshop-demo-mode`), short-
 * circuit to mock data instead of the real Tauri command. The
 * component never sees the branch; tile rendering is identical.
 * The check is per-call so a mid-poll toggle takes effect at the
 * next 10s tick. Both modules are statically imported because
 * `Workshop.svelte` consumes them too (scan/spotlight constants)
 * — they would land in the same chunk regardless. */
export async function getWorkshopDashboard(): Promise<WorkshopDashboard> {
  if (isDemoMode()) {
    return normalizeWorkshopDashboard(await getMockDashboard());
  }
  const payload = await invoke<WorkshopDashboard>("get_workshop_dashboard");
  return normalizeWorkshopDashboard(payload);
}

/** PR-242 / S250 finding 5 — normalise the S246 density-row arrays at
 *  the API boundary. A mid-upgrade backend (pre-v2.10.1) responds
 *  without these keys; `Array.isArray` guards the case where the
 *  payload carries a non-array (e.g. JSON `null`) for any of them.
 *  `today_invoice_total` defaults to 0 by the same rule. Use sites in
 *  `Workshop.svelte` keep their own `?? []` guards for defense-in-
 *  depth — the boundary is the canonical fix; the use-site guards
 *  survive a future caller that bypasses this function. */
function normalizeWorkshopDashboard(p: WorkshopDashboard): WorkshopDashboard {
  return {
    ...p,
    adapter_transitions: Array.isArray(p.adapter_transitions) ? p.adapter_transitions : [],
    work_order_rows: Array.isArray(p.work_order_rows) ? p.work_order_rows : [],
    low_stock_rows: Array.isArray(p.low_stock_rows) ? p.low_stock_rows : [],
    pending_qa_rows: Array.isArray(p.pending_qa_rows) ? p.pending_qa_rows : [],
    eligible_dispatch_rows: Array.isArray(p.eligible_dispatch_rows)
      ? p.eligible_dispatch_rows
      : [],
    pending_dispatch_rows: Array.isArray(p.pending_dispatch_rows)
      ? p.pending_dispatch_rows
      : [],
    today_invoice_rows: Array.isArray(p.today_invoice_rows) ? p.today_invoice_rows : [],
    today_invoice_total:
      typeof p.today_invoice_total === "number" && Number.isFinite(p.today_invoice_total)
        ? p.today_invoice_total
        : 0,
  };
}

// Exported solely so the vitest pin in `workshop-dashboard-safe-degrade`
// can call into the normaliser without standing up the Tauri invoke
// shim. Per CLAUDE.md rule 12 — the normaliser is the public contract.
export const __testHelpers = { normalizeWorkshopDashboard };

// ── S433 — multi-tenant CRUD + switcher ──────────────────────────────

/** S433 — tenant lifecycle state. Mirrors
 * `aberp::tenant_registry::TenantState`'s storage tokens. `demo` is the
 * bundled safety-net tenant seeded on fresh install (bootable, never
 * archivable). */
export type TenantState = "active" | "archived" | "demo";

/** S433 — one tenant row as the SPA sees it. Mirrors
 * `aberp::serve::TenantView`'s `#[derive(Serialize)]`. */
export interface TenantRow {
  slug: string;
  display_name: string;
  state: TenantState;
  created_at: string;
  /** True for the tenant this binary booted with. */
  running: boolean;
  /** S434 — per-tenant NAV-synchron flag. `false` → "LOCAL ONLY" badge +
   * the toggle reads "off". */
  nav_enabled: boolean;
  /** S441 — per-tenant DÁP/QES audit-chain flag. `true` → the row shows the
   * "Sign in with DÁP" button (structural stub). */
  dap_enabled: boolean;
  /** S443 — per-tenant QC stale-calibration window, in seconds (default
   * 86400 = 24h). The row exposes an editable hours control that writes
   * this back via `setQcCalibrationWindow`. */
  qc_calibration_stale_window_seconds: number;
}

/** S433 — `GET /api/tenants` response. Mirrors
 * `aberp::serve::TenantListResponse`. */
export interface TenantListResponse {
  tenants: TenantRow[];
  running_slug: string;
  /** S434 — operator preference: hide demo from the default view. */
  hide_demo: boolean;
  /** S434 — a real (Active, non-demo) tenant exists; gates the hide-demo
   * filter. */
  has_real_tenant: boolean;
}

/** S433 — `GET /api/tenants`. */
export async function listTenants(): Promise<TenantListResponse> {
  return invoke<TenantListResponse>("list_tenants");
}

/** S441 — a synthetic DÁP identity from the mock transport (structural
 * stub). The real overlay (OidcDapTransport) lands with szeusz.gov.hu RP
 * creds. */
export interface DapMockIdentity {
  subject: string;
  display_name: string;
  attested_at_utc: string;
  mock: boolean;
}

/** S441 — `POST /api/dap/mock-login`. Synthesises a test DÁP login. */
export async function dapMockLogin(): Promise<DapMockIdentity> {
  return invoke<DapMockIdentity>("dap_mock_login");
}

/** S433 — `POST /api/tenants`. Returns the refreshed list. */
export async function createTenant(
  slug: string,
  displayName: string,
): Promise<TenantListResponse> {
  return invoke<TenantListResponse>("create_tenant", {
    body: { slug, display_name: displayName },
  });
}

/** S433 — `POST /api/tenants/:slug/switch`. The backend writes the
 * switch hint + acks; the Tauri shell then drains + re-spawns the
 * backend so the next boot comes up as `slug`. */
export async function switchTenant(slug: string): Promise<unknown> {
  return invoke<unknown>("switch_tenant", { slug });
}

/** S433 — `POST /api/tenants/:slug/archive`. Returns the refreshed list. */
export async function archiveTenant(slug: string): Promise<TenantListResponse> {
  return invoke<TenantListResponse>("archive_tenant", { slug });
}

/** S433 — `POST /api/tenants/:slug/restore`. Returns the refreshed list. */
export async function restoreTenant(slug: string): Promise<TenantListResponse> {
  return invoke<TenantListResponse>("restore_tenant", { slug });
}

/** S434 — `POST /api/tenants/:slug/toggle-nav`. Flip a tenant's
 * NAV-synchron flag (takes effect on that tenant's next boot). Returns
 * the refreshed list. */
export async function toggleTenantNav(
  slug: string,
  enabled: boolean,
): Promise<TenantListResponse> {
  return invoke<TenantListResponse>("toggle_tenant_nav", {
    slug,
    body: { enabled },
  });
}

/** S434 — `POST /api/tenants/hide-demo`. Set the operator's hide-demo
 * preference. Returns the refreshed list. */
export async function setHideDemo(hide: boolean): Promise<TenantListResponse> {
  return invoke<TenantListResponse>("set_hide_demo", { body: { hide } });
}

// ── S440 (ADR-0068) — purchase orders ────────────────────────────────

/** S440 — PO lifecycle state. Mirrors `aberp::purchasing::PoState`. */
export type PoState =
  | "draft"
  | "issued_to_vendor"
  | "partially_received"
  | "received"
  | "closed"
  | "cancelled";

/** S440 — one purchase-order header. Mirrors
 * `aberp::purchasing::PurchaseOrder`. Money is integer minor units; the
 * `currency` is a free ISO-4217 token (not the NAV fiscal Currency enum). */
export interface PurchaseOrder {
  po_id: string;
  po_number: string;
  vendor_partner_id: string;
  currency: string;
  subtotal_minor: number;
  vat_rate_pct: number;
  vat_minor: number;
  total_minor: number;
  state: PoState;
  /** AVL status snapshot at create (`null` = vendor unlisted). Drives the
   * Conditional yellow chip. */
  vendor_avl_status: ApprovedStatus | null;
  issued_at_utc: string | null;
  expected_delivery_utc: string | null;
  notes: string;
  requested_by_operator: string;
  approved_by_operator: string | null;
  approved_at_utc: string | null;
  created_at_utc: string;
}

/** S440 — one PO line. Mirrors `aberp::purchasing::PoLine`. */
export interface PoLine {
  pol_id: string;
  po_id: string;
  product_id: string | null;
  description: string;
  quantity: number;
  unit_price_minor: number;
  currency: string;
  line_total_minor: number;
  expected_heat_lot_required: boolean;
  received_quantity: number;
}

/** S440 — one receipt row. Mirrors `aberp::purchasing::PoReceiptLine`. */
export interface PoReceiptLine {
  por_id: string;
  po_id: string;
  pol_id: string;
  received_at_utc: string;
  received_by_operator: string;
  delivery_note_number: string;
  received_quantity: number;
  inspection_pass: boolean;
  inspection_notes: string;
  heat_lot_assigned: string | null;
  ncr_id: string | null;
}

/** S440 — PO detail: header + lines + receipts. */
export interface PoDetail extends PurchaseOrder {
  lines: PoLine[];
  receipts: PoReceiptLine[];
}

/** S440 — one line in a create-PO request. */
export interface NewPoLineInput {
  product_id?: string | null;
  description: string;
  quantity: number;
  unit_price_minor: number;
  expected_heat_lot_required: boolean;
}

/** S440 — create-PO request body. */
export interface NewPoInput {
  vendor_partner_id: string;
  currency: string;
  vat_rate_pct: number;
  expected_delivery_utc?: string | null;
  notes: string;
  lines: NewPoLineInput[];
}

/** S440 — one line in a receive request. */
export interface ReceiptLineInput {
  pol_id: string;
  received_quantity: number;
  inspection_pass: boolean;
  inspection_notes: string;
  heat_lot?: string | null;
}

/** S440 — receive request body. */
export interface NewReceiptInput {
  delivery_note_number: string;
  lines: ReceiptLineInput[];
}

/** S440 — `GET /api/purchase-orders` (optionally filtered). */
export async function listPurchaseOrders(filters?: {
  state?: PoState;
  vendorPartnerId?: string;
  from?: string;
  to?: string;
}): Promise<PurchaseOrder[]> {
  const res = await invoke<{ purchase_orders: PurchaseOrder[] }>(
    "list_purchase_orders",
    {
      stateFilter: filters?.state ?? null,
      vendorPartnerId: filters?.vendorPartnerId ?? null,
      from: filters?.from ?? null,
      to: filters?.to ?? null,
    },
  );
  return res.purchase_orders;
}

/** S440 — `POST /api/purchase-orders`. A blocked AVL vendor throws the
 * forwarder's 409 error string. */
export async function createPurchaseOrder(
  body: NewPoInput,
): Promise<PurchaseOrder> {
  return invoke<PurchaseOrder>("create_purchase_order", { body });
}

/** S440 — `GET /api/purchase-orders/:id` (detail). */
export async function getPurchaseOrder(poId: string): Promise<PoDetail> {
  return invoke<PoDetail>("get_purchase_order", { poId });
}

/** S440 — `POST /api/purchase-orders/:id/transition`. `approvedByOperator`
 * is required (non-null) when issuing. */
export async function transitionPurchaseOrder(
  poId: string,
  toState: PoState,
  approvedByOperator?: string,
): Promise<PurchaseOrder> {
  return invoke<PurchaseOrder>("transition_purchase_order", {
    poId,
    body: {
      to_state: toState,
      approved_by_operator: approvedByOperator ?? null,
    },
  });
}

/** S440 — `POST /api/purchase-orders/:id/receive`. */
export async function receivePurchaseOrder(
  poId: string,
  body: NewReceiptInput,
): Promise<PurchaseOrder> {
  return invoke<PurchaseOrder>("receive_purchase_order", { poId, body });
}

// ── S443 / ADR-0092 — QC inspections (inspection plans + recorded results) ──

/** S443 — closed-vocab inspection verdict. Mirrors the Rust
 * `qc::Verdict` enum. `pass` → in tolerance; `minor` / `major` →
 * out-of-tolerance severities; `critical` → severe deviation; and
 * `calibration_stale` → the measuring probe's last calibration is
 * past the per-tenant window so the value is not trusted. The SPA
 * dispatches the chip colour on this via `verdictChipClass`. */
export type Verdict =
  | "pass"
  | "minor"
  | "major"
  | "critical"
  | "calibration_stale";

/** S443 — closed-vocab measurement source. `manual` → operator keyed
 * the value; `probe` → on-machine touch probe; `cmm` → coordinate
 * measuring machine; `other` → any future ingest path. */
export type QcSource = "manual" | "probe" | "cmm" | "other";

/** S443 — one inspection-plan row (master data). Mirrors the Rust
 * `qc::InspectionPlan` serialize shape. A plan binds a measurable
 * feature on a product to a nominal value + symmetric-or-asymmetric
 * tolerance band; recording an inspection against it computes the
 * deviation + verdict. `archived_at` is non-null only for
 * soft-deleted plans (the list hides them by default). */
export interface InspectionPlan {
  /** Prefixed-ULID plan id. */
  plan_id: string;
  product_id: string;
  feature_name: string;
  nominal_value: number;
  upper_tol: number;
  lower_tol: number;
  units: string;
  /** Optional probe-cycle id binding this plan to an on-machine
   * cycle; `null` for manually-measured features. */
  optional_probe_cycle_id: string | null;
  enabled: boolean;
  created_at: string;
  archived_at: string | null;
}

/** S443 — one recorded QC inspection. Mirrors the Rust
 * `qc::QcInspection` serialize shape. The plan's nominal + tolerances
 * are denormalised onto the row at record time so a later plan edit
 * never rewrites history; `deviation` + `verdict` are computed
 * server-side. `auto_ncr_id` is non-null when an out-of-tolerance
 * verdict auto-created an NCR (S439). */
export interface QcInspection {
  qci_id: string;
  measured_at_utc: string;
  source: QcSource;
  source_event_id: string | null;
  inspection_plan_id: string;
  feature_name: string;
  nominal_value: number;
  upper_tol: number;
  lower_tol: number;
  units: string;
  actual_value: number;
  deviation: number;
  verdict: Verdict;
  probe_serial: string | null;
  last_calibration_at_utc: string | null;
  calibration_stale_at_event: boolean;
  auto_ncr_id: string | null;
  linked_part_uid: string | null;
  linked_heat_lot: string | null;
  linked_wo_id: string | null;
  recorded_by: string;
  created_at: string;
}

/** S443 — request body for `create_inspection_plan` /
 * `update_inspection_plan`. */
export interface InspectionPlanInputs {
  product_id: string;
  feature_name: string;
  nominal_value: number;
  upper_tol: number;
  lower_tol: number;
  units: string;
  optional_probe_cycle_id?: string | null;
  enabled: boolean;
}

/** S443 — request body for `record_qc_inspection`. */
export interface RecordQcInspectionBody {
  plan_id: string;
  actual_value: number;
  units?: string;
  source?: QcSource;
  probe_serial?: string | null;
  last_calibration_at?: string | null;
  wo_id?: string | null;
  part_uid?: string | null;
}

/** S443 — `GET /api/inspection-plans` (active plans, optionally
 * filtered to one product / including archived). */
export async function listInspectionPlans(params?: {
  productId?: string;
  includeArchived?: boolean;
}): Promise<{ plans: InspectionPlan[] }> {
  return invoke<{ plans: InspectionPlan[] }>("list_inspection_plans", {
    productId: params?.productId ?? null,
    includeArchived: params?.includeArchived ?? null,
  });
}

/** S443 — `POST /api/inspection-plans`. */
export async function createInspectionPlan(
  body: InspectionPlanInputs,
): Promise<InspectionPlan> {
  return invoke<InspectionPlan>("create_inspection_plan", { body });
}

/** S443 — `PUT /api/inspection-plans/:id`. */
export async function updateInspectionPlan(
  planId: string,
  body: InspectionPlanInputs,
): Promise<InspectionPlan> {
  return invoke<InspectionPlan>("update_inspection_plan", { planId, body });
}

/** S443 — `DELETE /api/inspection-plans/:id` (soft-delete / archive). */
export async function archiveInspectionPlan(
  planId: string,
): Promise<{ ok: true }> {
  return invoke<{ ok: true }>("archive_inspection_plan", { planId });
}

/** S443 — `POST /api/qc-inspections` (record a measurement; an out-of-
 * tolerance verdict may auto-create an NCR, returned in `auto_ncr`). */
export async function recordQcInspection(
  body: RecordQcInspectionBody,
): Promise<{ inspection: QcInspection; auto_ncr: unknown | null }> {
  return invoke<{ inspection: QcInspection; auto_ncr: unknown | null }>(
    "record_qc_inspection",
    { body },
  );
}

/** S443 — `GET /api/qc-inspections` (filter by WO and/or part UID). */
export async function listQcInspections(params?: {
  woId?: string;
  partUid?: string;
}): Promise<{ inspections: QcInspection[] }> {
  return invoke<{ inspections: QcInspection[] }>("list_qc_inspections", {
    woId: params?.woId ?? null,
    partUid: params?.partUid ?? null,
  });
}

// ── ADR-0199 — QC/AS9102 FAIR + Certificate-of-Conformance reports ──────
//
// A report is a FROZEN snapshot: draft → issue (freezes the bytes + pins a
// SHA-256) → optionally void/supersede. `disposition` is computed
// server-side, never sent. Only four fields change after issuance
// (rendered_sha256, dsp_id, state, superseded_by_qcr_id); the rest are the
// draft-time snapshot. Routes are Defense-only — on Portable the invoke
// rejects (edition without the report layer).

/** Report kind as it reads back on `QcReport.report_kind` (serde form). */
export type QcReportKind =
  | "dimensional_inspection"
  | "certificate_of_conformance"
  | "as9102_fair";
/** Storage token used to DRAFT a kind. Identical to the wire form EXCEPT a
 * Certificate of Conformance is drafted as `"coc"` but reads back as
 * `"certificate_of_conformance"`. Keep the two apart — see
 * `lib/qc-reports.ts` for the mapping. */
export type QcReportKindInput = "dimensional_inspection" | "coc" | "as9102_fair";
export type QcReportTemplate = "aben_standard" | "as9102_rev_c" | "coc_only";
export type QcReportState = "drafted" | "issued" | "superseded" | "voided";
/** Computed by the backend. `accept` / `accept_with_ncr` permit shipment;
 * `reject` / `incomplete` block it. */
export type QcDisposition = "accept" | "accept_with_ncr" | "reject" | "incomplete";
/** AS9102 characteristic accountability. A required characteristic with no
 * measurement is a `not_measured` row and forces `incomplete`. */
export type QcAccountability = "measured" | "not_measured" | "not_applicable";
export type QcCharacteristicDesignator =
  | "key"
  | "critical"
  | "major"
  | "minor"
  | "none";
export type QcCharacteristicType =
  | "dimensional"
  | "material"
  | "process"
  | "note"
  | "functional";
export type QcInspectionMethod =
  | "on_machine_probe"
  | "cmm"
  | "gauge"
  | "visual"
  | "cert_review";

/** One QC report header. Mirrors the Rust `aberp_qa::qc::QcReport` serialize
 * shape (no struct rename → snake_case field names verbatim). Everything
 * except `rendered_sha256` / `dsp_id` / `state` / `superseded_by_qcr_id` is
 * frozen at draft time. */
export interface QcReport {
  qcr_id: string;
  /** Allocated at draft/freeze (monotonic per year) and stable thereafter —
   * a drafted report already carries its number. */
  report_number: string;
  report_kind: QcReportKind;
  template: QcReportTemplate;
  state: QcReportState;
  wo_id: string;
  product_id: string;
  /** Bound only at ship time; null for a drafted/issued-but-unshipped report. */
  dsp_id: string | null;
  partner_id: string;
  source_quote_id: string | null;
  drawing_number: string | null;
  drawing_rev: string | null;
  customer_name: string | null;
  customer_address_line: string | null;
  customer_purchase_order: string | null;
  qty_reported: number;
  serial_range: string | null;
  heat_lot_reference: string | null;
  mill_cert_id: string | null;
  machine_id: string | null;
  program_id: string | null;
  disposition: QcDisposition;
  characteristics_required: number;
  characteristics_measured: number;
  characteristics_passed: number;
  characteristics_failed: number;
  characteristics_unaccounted: number;
  /** SHA-256 (lowercase hex) of the issued bytes; null until issued. */
  rendered_sha256: string | null;
  renderer_version: string | null;
  issued_at_utc: string | null;
  issued_by: string | null;
  superseded_by_qcr_id: string | null;
  created_at: string;
  created_by: string;
  notes: string | null;
}

/** One frozen report line (a characteristic on a unit). Mirrors
 * `aberp_qa::qc::QcReportLine`. */
export interface QcReportLine {
  qcrl_id: string;
  qcr_id: string;
  line_no: number;
  part_serial: string | null;
  part_uid: string | null;
  characteristic_number: string | null;
  characteristic_name: string;
  characteristic_designator: QcCharacteristicDesignator | null;
  characteristic_type: QcCharacteristicType;
  inspection_method: QcInspectionMethod | null;
  sheet_zone: string | null;
  nominal_value: number | null;
  upper_tol: number | null;
  lower_tol: number | null;
  units: string | null;
  actual_value: number | null;
  deviation: number | null;
  verdict: Verdict | null;
  accountability: QcAccountability;
  qci_id: string | null;
  measured_at_utc: string | null;
  measured_by: string | null;
  probe_serial: string | null;
  created_at: string;
  required: boolean;
}

/** A report plus its frozen lines (`GET`/`POST`/`issue` payload). */
export interface ReportWithLines {
  report: QcReport;
  lines: QcReportLine[];
}

/** Body for `draftQcReport`. `report_kind` uses the INPUT token set (CoC =
 * `"coc"`). Absent `report_kind` → dimensional inspection; absent `template`
 * → the partner's default. */
export interface DraftQcReportBody {
  wo_id: string;
  report_kind?: QcReportKindInput;
  template?: QcReportTemplate;
  notes?: string;
}

/** Body for `voidQcReport`. `reason` is required; a `superseded_by_qcr_id`
 * marks the report `superseded` rather than `voided`. */
export interface VoidQcReportBody {
  reason: string;
  superseded_by_qcr_id?: string | null;
}

/** ADR-0199 — `GET /api/qc-reports?wo_id=` (reports for a work order). */
export async function listQcReports(
  woId: string,
): Promise<{ reports: QcReport[] }> {
  return invoke<{ reports: QcReport[] }>("list_qc_reports", { woId });
}

/** ADR-0199 — `POST /api/qc-reports` (draft against a work order). */
export async function draftQcReport(
  body: DraftQcReportBody,
): Promise<ReportWithLines> {
  return invoke<ReportWithLines>("draft_qc_report", { body });
}

/** ADR-0199 — `GET /api/qc-reports/:id`. */
export async function getQcReport(qcrId: string): Promise<ReportWithLines> {
  return invoke<ReportWithLines>("get_qc_report", { qcrId });
}

/** ADR-0199 — `POST /api/qc-reports/:id/issue` (freeze + pin the SHA). */
export async function issueQcReport(qcrId: string): Promise<ReportWithLines> {
  return invoke<ReportWithLines>("issue_qc_report", { qcrId });
}

/** ADR-0199 — `POST /api/qc-reports/:id/void`. */
export async function voidQcReport(
  qcrId: string,
  body: VoidQcReportBody,
): Promise<{ ok: true }> {
  return invoke<{ ok: true }>("void_qc_report", { qcrId, body });
}

/** ADR-0199 — `GET /api/dispatches/:id/qc-reports` (bound at ship time). */
export async function listDispatchQcReports(
  dspId: string,
): Promise<{ reports: QcReport[] }> {
  return invoke<{ reports: QcReport[] }>("list_dispatch_qc_reports", { dspId });
}

/** ADR-0199 — `POST /api/partners/:id/qc-report-template` (set/clear the
 * per-partner override; `template: null` clears it). */
export async function setPartnerQcReportTemplate(
  partnerId: string,
  template: QcReportTemplate | null,
): Promise<{ ok: true; template: QcReportTemplate | null }> {
  return invoke<{ ok: true; template: QcReportTemplate | null }>(
    "set_partner_qc_report_template",
    { partnerId, body: { template } },
  );
}

/** ADR-0199 — `GET /api/qc-reports/:id/pdf`. Returns a `Blob`
 * (`application/pdf`); a voided/superseded report rejects (409 → no
 * document). Same posture as `downloadInvoicePdf`. */
export async function downloadQcReportPdf(qcrId: string): Promise<Blob> {
  const bytes = await invoke<number[]>("download_qc_report_pdf", { qcrId });
  return new Blob([new Uint8Array(bytes)], { type: "application/pdf" });
}

/** S443 — `GET /api/qc-inspections/stale-calibration` (probes whose
 * last calibration is past the per-tenant window). */
export async function qcStaleCalibration(): Promise<{ stale: QcInspection[] }> {
  return invoke<{ stale: QcInspection[] }>("qc_stale_calibration", {});
}

/** S443 — `PUT /api/tenants/:slug/qc-calibration-window` (set the
 * per-tenant stale-calibration window, in seconds). */
export async function setQcCalibrationWindow(
  slug: string,
  seconds: number,
): Promise<{ ok: boolean; seconds: number }> {
  return invoke<{ ok: boolean; seconds: number }>("set_qc_calibration_window", {
    slug,
    body: { seconds },
  });
}

// ── ADR-0129 P1b — CNC programs (Defense only) ───────────────────────

/** D8 states of a stored CNC program. Only `released` may run production. */
export type CamState =
  | "draft"
  | "dry_run_recorded"
  | "released_first_article"
  | "released";

/** The machine profile drafts are made against (D12). */
export interface CamMachineProfile {
  name: string;
  control: string;
  max_spindle_rpm: number;
  clearance_above_part_mm: number;
  verified: boolean;
  /** Cycle-time estimate inputs (D22), placeholders until measured. */
  rapid_mm_min: number;
  tool_change_s: number;
  /** D31: how the template expects the part to be held. */
  setup_template: string[];
}

/** D22 — estimate read off the posted program; never an actual. */
export interface CamCycleTime {
  total_s: number;
  rapid_s: number;
  feed_s: number;
  dwell_s: number;
  tool_change_s: number;
  tool_changes: number;
  feed_moves_without_f: number;
}

/** D19 — a tool in the shop's library (`aberp::cam_tools::CamTool`). */
export interface CamTool {
  tool_id: string;
  tool_number: number;
  kind: string;
  diameter_mm: number;
  point_angle_deg: number;
  spindle_rpm: number;
  feed_mm_min: number;
  peck_depth_mm: number | null;
  description: string;
  active: boolean;
  updated_by: string;
  updated_at_utc: string;
  /** End mills only (P2b). */
  plunge_feed_mm_min: number | null;
  step_down_mm: number | null;
  max_depth_mm: number | null;
}

/** P2b: what a program mills, and the recesses it leaves alone. */
export interface CamMilling {
  milled: {
    kind: "pocket" | "outline";
    face: string | null;
    tool_number: number;
    z_top: number;
    z_bottom: number;
  }[];
  not_milled: { face: string; x: number; y: number; z: number; reason: string }[];
}

export interface CamToolInput {
  tool_number: number;
  kind: string;
  diameter_mm: number;
  point_angle_deg: number;
  spindle_rpm: number;
  feed_mm_min: number;
  peck_depth_mm: number | null;
  description: string;
  active: boolean;
  plunge_feed_mm_min: number | null;
  step_down_mm: number | null;
  max_depth_mm: number | null;
}

export interface CamMachineInfo {
  machine: CamMachineProfile;
  freecad_version: string;
}

/** One drill the operator has on the machine (`aberp_cam_wrapper::Drill`). */
export interface CamDrill {
  tool_number: number;
  diameter_mm: number;
  point_angle_deg: number;
  spindle_rpm: number;
  feed_mm_min: number;
  peck_depth_mm: number | null;
}

export interface CamDrilledHole {
  x: number;
  y: number;
  diameter_mm: number;
  through: boolean;
  tool_number: number;
  z_top: number;
  tip_z: number;
}

export interface CamBoreNotDrilled {
  face: string;
  diameter_mm: number;
  x: number;
  y: number;
  z: number;
  axis: [number, number, number];
}

/** Mirrors `aberp::cam_programs::CamProgram`. */
export interface CamProgram {
  program_id: string;
  program_sha256: string;
  program_number: number;
  step_sha256: string;
  step_filename: string;
  job_sha256: string | null;
  machine_name: string;
  machine_verified: boolean;
  freecad_version: string;
  request: unknown;
  holes: CamDrilledHole[];
  bores_not_drilled: CamBoreNotDrilled[];
  work_order_id: string | null;
  state: CamState;
  created_by: string;
  created_at_utc: string;
  cycle_time: CamCycleTime | null;
  milling: CamMilling | null;
}

export interface CamProgramEvent {
  event_id: string;
  action: string;
  from_state: string;
  to_state: string;
  operator_user_id: string;
  detail: Record<string, unknown>;
  at_utc: string;
}

export interface CamProgramDetail extends CamProgram {
  events: CamProgramEvent[];
}

/** `POST /api/cam/programs` body (`GenerateInput`). */
export interface CamGenerateBody {
  step_filename: string;
  step_base64: string;
  program_number: number;
  through_breakthrough_mm: number;
  /** T numbers from the tool library (D20); empty = every active drill. */
  tool_numbers: number[];
  mill_pockets: boolean;
  mill_outline: boolean;
  outline_clear_of_clamps: boolean;
  work_order_id: string | null;
}

/** D4.3 — the dry-run record (`DryRunInput`). */
export interface CamDryRunBody {
  machine: string;
  graphic_check: boolean;
  air_cut: boolean;
  single_block_reduced_overrides: boolean;
  tool_lengths_checked: boolean;
  machine_limits_checked: boolean;
  notes: string;
}

export type CamStepBody =
  | { step: "dry-run"; body: CamDryRunBody }
  | { step: "release"; body: { program_sha256: string } }
  | {
      step: "first-article";
      body: { passed: boolean; inspection_ref: string; notes: string };
    }
  | { step: "withdraw"; body: { reason: string } };

export async function listCamTools(): Promise<CamTool[]> {
  return invoke<CamTool[]>("list_cam_tools");
}

/** Create (no id) or update a tool. Tools are never deleted (D19). */
export async function saveCamTool(
  id: string | null,
  body: CamToolInput,
): Promise<CamTool> {
  return invoke<CamTool>("save_cam_tool", { id, body });
}

export async function getCamMachine(): Promise<CamMachineInfo> {
  return invoke<CamMachineInfo>("cam_machine");
}

export async function listCamPrograms(): Promise<CamProgram[]> {
  return invoke<CamProgram[]>("list_cam_programs");
}

export async function getCamProgram(id: string): Promise<CamProgramDetail> {
  return invoke<CamProgramDetail>("get_cam_program", { id });
}

/** The stored program bytes as text (Fanuc programs are ASCII). */
export async function downloadCamProgramText(id: string): Promise<string> {
  const bytes = await invoke<number[]>("download_cam_program", { id });
  return new TextDecoder().decode(new Uint8Array(bytes));
}

export async function generateCamProgram(
  body: CamGenerateBody,
): Promise<CamProgram> {
  return invoke<CamProgram>("generate_cam_program", { body });
}

export async function camProgramStep(
  id: string,
  s: CamStepBody,
): Promise<CamProgram> {
  return invoke<CamProgram>("cam_program_step", {
    id,
    step: s.step,
    body: s.body,
  });
}
