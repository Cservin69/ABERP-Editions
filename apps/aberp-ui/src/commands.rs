//! `#[tauri::command]` surface — the four read-only routes the SPA
//! consumes. Each forwards to the loopback `aberp serve` listener
//! with the bearer header attached and the response body relayed as
//! `serde_json::Value` (so the SPA can render arbitrary JSON without
//! a separate DTO layer per ADR-0021 §Part B).
//!
//! Errors are stringified at the boundary: Tauri commands serialise
//! to JSON, and `anyhow::Error` is not Serialize. Loud-fail wording
//! is preserved verbatim — the SPA renders the message in a banner
//! per rule 12.

use anyhow::Context;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State};

use crate::{boot_backend, mark_post_setup_state, AppState, BootStatus};

/// `GET /health` — unauthenticated on the backend, but we still
/// route it through the same pinned client so the SPA never bypasses
/// the trust boundary.
#[tauri::command]
pub async fn health(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/health", false).await
}

/// S166 / prod-prep PR #2 — `POST /health/acknowledge-first-prod-launch`.
/// The `FirstProdLaunchModal` POSTs here when the operator types `ABERP`
/// and clicks Proceed on the one-time first-production-launch confirm.
/// No body — the backend stamps the `~/.aberp/prod/.first-launch-acknowledged`
/// touchfile and writes the permanent `FirstProdLaunchAcknowledged` audit
/// entry. Returns `{ acknowledged_at }`.
#[tauri::command]
pub async fn acknowledge_first_prod_launch(state: State<'_, AppState>) -> Result<Value, String> {
    forward_post(&state, "/health/acknowledge-first-prod-launch", Value::Null).await
}

/// `GET /invoices` — authenticated; returns the list shape derived
/// per ADR-0009 §2.
#[tauri::command]
pub async fn list_invoices(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/invoices", true).await
}

/// `GET /invoices/<id>` — authenticated; returns the single-invoice
/// detail plus its full audit-ledger trail.
#[tauri::command]
pub async fn get_invoice(state: State<'_, AppState>, invoice_id: String) -> Result<Value, String> {
    validate_invoice_id(&invoice_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/invoices/{invoice_id}");
    forward_get(&state, &path, true).await
}

/// `GET /audit/<invoice_id>` — authenticated; the evidence-bundle
/// drill-down per ADR-0009 §8.
#[tauri::command]
pub async fn get_audit(state: State<'_, AppState>, invoice_id: String) -> Result<Value, String> {
    validate_invoice_id(&invoice_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/audit/{invoice_id}");
    forward_get(&state, &path, true).await
}

/// S424 / session-424 — `GET /api/audit-events` (the cross-domain audit
/// screen). Every filter facet is an optional query param assembled here;
/// an absent / blank facet is omitted so the backend's scalar `Query`
/// decode never sees an empty value. The backend does the index-free
/// scan + filter + sort + paginate ([[no-sql-specific]]).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn list_audit_events(
    state: State<'_, AppState>,
    from: Option<String>,
    to: Option<String>,
    kinds: Option<String>,
    domains: Option<String>,
    subject: Option<String>,
    operator: Option<String>,
    q: Option<String>,
    sort: Option<String>,
    dir: Option<String>,
    after_seq: Option<u64>,
    limit: Option<u32>,
    heartbeats: Option<bool>,
) -> Result<Value, String> {
    let mut params: Vec<String> = Vec::new();
    let mut push_str = |k: &str, v: &Option<String>| {
        if let Some(s) = v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            params.push(format!("{k}={}", urlencode(s)));
        }
    };
    push_str("from", &from);
    push_str("to", &to);
    push_str("kinds", &kinds);
    push_str("domains", &domains);
    push_str("subject", &subject);
    push_str("operator", &operator);
    push_str("q", &q);
    push_str("sort", &sort);
    push_str("dir", &dir);
    if let Some(n) = after_seq {
        params.push(format!("after_seq={n}"));
    }
    if let Some(n) = limit {
        params.push(format!("limit={n}"));
    }
    if let Some(b) = heartbeats {
        params.push(format!("heartbeats={b}"));
    }
    let path = if params.is_empty() {
        "/api/audit-events".to_string()
    } else {
        format!("/api/audit-events?{}", params.join("&"))
    };
    forward_get(&state, &path, true).await
}

/// S424 — `GET /api/audit-events/:seq` — the single FULL entry (payload
/// included) for the row-expand drill-down. The SPA redacts sensitive
/// payload fields client-side before render.
#[tauri::command]
pub async fn get_audit_event(state: State<'_, AppState>, seq: u64) -> Result<Value, String> {
    let path = format!("/api/audit-events/{seq}");
    forward_get(&state, &path, true).await
}

/// S426 / ADR-0082 — `GET /api/snapshots` — list managed DB snapshots
/// (seq / timestamp / size / validation / age) for the Snapshots tab.
#[tauri::command]
pub async fn list_snapshots(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/snapshots", true).await
}

/// S429 — `GET /api/calibration` — read-only closed-loop calibration page model
/// (per-family coefficient + recent samples + recent skips).
#[tauri::command]
pub async fn get_calibration(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/calibration", true).await
}

/// S426 / ADR-0082 — `POST /api/snapshots/now` — take one validated
/// snapshot immediately and apply retention.
#[tauri::command]
pub async fn snapshot_now(state: State<'_, AppState>) -> Result<Value, String> {
    forward_post(&state, "/api/snapshots/now", serde_json::json!({})).await
}

/// S426 / ADR-0082 — `POST /api/snapshots/restore` — guarded restore. The
/// backend refuses (400) without `confirm` or onto any live `~/.aberp` DB.
#[tauri::command]
pub async fn restore_snapshot(
    state: State<'_, AppState>,
    selector: String,
    to: String,
    confirm: bool,
) -> Result<Value, String> {
    let body = serde_json::json!({ "selector": selector, "to": to, "confirm": confirm });
    forward_post(&state, "/api/snapshots/restore", body).await
}

/// PR-44ε.UI / session-58 — `GET /invoices/<id>/pdf`; returns the
/// raw PDF bytes for the SPA's "Download PDF" button on the invoice
/// detail modal. Unlike the other commands here, the response body
/// is binary (`application/pdf`), not JSON; the bytes are relayed to
/// the SPA as a `Vec<u8>` and the SPA re-wraps them in a `Blob` for
/// the browser-side download trigger.
#[tauri::command]
pub async fn download_invoice_pdf(
    state: State<'_, AppState>,
    invoice_id: String,
) -> Result<Vec<u8>, String> {
    validate_invoice_id(&invoice_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/invoices/{invoice_id}/pdf");
    forward_get_bytes(&state, &path).await
}

/// PR-44ζ / session-59 — `POST /invoices/issue`; the SPA's "+ New
/// Invoice" form posts the composed body here. The body is forwarded
/// verbatim — the typed shape lives on the backend's
/// `IssueInvoiceRequest` and on the SPA's `composeIssueInvoiceBody`
/// composer (`issue-invoice.ts`); this command is the pass-through
/// seam.
///
/// Returns the backend's typed response body
/// (`{invoice_id, invoice_number, state}`); the SPA navigates the
/// detail modal open on the returned `invoice_id`.
#[tauri::command]
pub async fn issue_invoice(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/invoices/issue", body).await
}

/// PR-44η / session-60 — `POST /invoices/<id>/submit`; the SPA's
/// "Submit to NAV" button on the invoice-detail modal posts here.
/// No body — the backend resolves the on-disk NAV XML + supplier
/// tax number from the audit ledger server-side per A162.
///
/// Returns the backend's typed response body (`{invoice_id,
/// transaction_id, state, entries_verified}`). On precondition
/// mismatch (invoice not in `Ready`) the backend returns 409; the
/// SPA renders the typed error body inline per A157.
#[tauri::command]
pub async fn submit_invoice_to_nav(
    state: State<'_, AppState>,
    invoice_id: String,
) -> Result<Value, String> {
    validate_invoice_id(&invoice_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/invoices/{invoice_id}/submit");
    forward_post(&state, &path, Value::Null).await
}

/// PR-44η / session-60 — `POST /invoices/<id>/poll-ack`; the SPA's
/// "Poll ack now" button on the invoice-detail modal posts here.
/// No body — the backend resolves the NAV transactionId from the
/// audit ledger server-side per the same posture as the CLI's
/// `aberp poll-ack`.
///
/// Returns the backend's typed response body (`{invoice_id, state,
/// attempts_made, transaction_id, diagnostic, entries_verified}`).
/// On precondition mismatch (invoice not in `Submitted` or
/// `PendingNavExists`) the backend returns 409; the SPA renders the
/// typed error body inline per A157.
#[tauri::command]
pub async fn poll_ack(state: State<'_, AppState>, invoice_id: String) -> Result<Value, String> {
    validate_invoice_id(&invoice_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/invoices/{invoice_id}/poll-ack");
    forward_post(&state, &path, Value::Null).await
}

/// PR-47α / session-64 — `POST /api/invoices/<id>/storno`; the SPA's
/// "Cancel invoice (storno)" button on the invoice-detail modal posts
/// here. The backend resolves the operator's original invoice-content
/// JSON from the side-stored `<ULID>.input.json` (per A174) and the
/// base's NAV XML path from the audit ledger.
///
/// PR-83 — the body now carries an optional buyer-facing storno
/// reason ("Sztornó indoka / Storno reason"). Wire shape:
/// `{ "stornoReason": <string> | null }`. The body is forwarded
/// verbatim — the typed shape lives on the backend's
/// `StornoInvoiceRequest`; this command is the pass-through seam.
/// A `null` reason matches the pre-PR-83 wire (no buyer-facing
/// reason); CLI fallback unaffected.
///
/// Returns the backend's typed response body (`{invoice_id,
/// invoice_number, state, modification_index, entries_verified}`).
/// On precondition mismatch (base not in `Finalized`) the backend
/// returns 409; the SPA renders the typed error body inline per A157.
#[tauri::command]
pub async fn cancel_invoice_storno(
    state: State<'_, AppState>,
    invoice_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_invoice_id(&invoice_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/invoices/{invoice_id}/storno");
    forward_post(&state, &path, body).await
}

/// PR-47β / session-65 — `POST /api/invoices/<id>/modification`; the
/// SPA's "Amend invoice (modification)" button on the invoice-detail
/// modal posts here with the operator-edited body (full corrected
/// invoice content + operator-supplied `modificationDate`). Unlike
/// storno, modification IS operator-edited — the new wire content can
/// differ from the base's, but the currency must match (ADR-0037 §4
/// invariant C6, enforced 400 at the route layer).
///
/// Returns the backend's typed response body (`{invoice_id,
/// invoice_number, state, modification_index, entries_verified}`).
/// On precondition mismatch (base not in `Finalized` or `Amended`)
/// the backend returns 409; on C6 mismatch the backend returns 400.
/// The SPA renders both inline per A157.
#[tauri::command]
pub async fn amend_invoice_modification(
    state: State<'_, AppState>,
    invoice_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_invoice_id(&invoice_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/invoices/{invoice_id}/modification");
    forward_post(&state, &path, body).await
}

/// PR-70 / ADR-0039 — `POST /api/invoices/<id>/mark-paid`; the SPA's
/// "Mark as paid" button on the invoice-detail modal posts here with
/// the operator-supplied payment metadata (paid_at + amount_minor +
/// currency + method + optional reference). Records the payment as
/// operational audit metadata WITHOUT changing the NAV regulatory
/// state ladder.
///
/// Returns the backend's typed response body (`{invoice_id, payment,
/// entries_verified}`). Failure modes:
///   - 400 — invalid paid_at format OR currency mismatch with invoice.
///   - 409 — invoice not in `Finalized` state, OR already paid (the
///     409 body carries the existing payment record so the SPA can
///     render the duplicate gracefully).
///   - 500 — propagated audit-write / chain-verify error.
#[tauri::command]
pub async fn mark_invoice_paid(
    state: State<'_, AppState>,
    invoice_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_invoice_id(&invoice_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/invoices/{invoice_id}/mark-paid");
    forward_post(&state, &path, body).await
}

/// PR-47β / session-65 — `GET /api/invoices/<id>/issuance-input`;
/// returns the operator's original [`InvoiceInputJson`] side-stored
/// alongside the NAV XML at issuance time (per A174). The SPA's
/// modification modal calls this on open to pre-fill its form fields
/// so the operator edits in place rather than retyping.
///
/// On 404 (no side-stored input — CLI-issued or pre-PR-47α SPA-issued)
/// the forwarding helper surfaces the error string; the SPA detects
/// the "no side-stored issuance input" message and falls back to a
/// fresh empty form with an explanatory banner.
#[tauri::command]
pub async fn get_issuance_input(
    state: State<'_, AppState>,
    invoice_id: String,
) -> Result<Value, String> {
    validate_invoice_id(&invoice_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/invoices/{invoice_id}/issuance-input");
    forward_get(&state, &path, true).await
}

/// PR-45a / session-61 — boot lifecycle snapshot the SPA polls
/// while it's deciding which screen to render. Returns a JSON object
/// with three fields:
///
///   - `status`: one of `"starting"`, `"ready"`, `"failed"`.
///   - `error`: error message (`string` iff `status == "failed"`,
///     `null` otherwise).
///   - `recent_logs`: array of strings (oldest first) — the last N
///     backend stderr lines, so the SPA's loading pane shows what
///     the backend is doing during the cold-boot window. The buffer
///     is bounded by `RECENT_LOGS_CAP` (20 lines).
///
/// The SPA polls this every few hundred ms while the backend isn't
/// `ready`; once `ready` the SPA mounts the existing screens and
/// stops polling. A `failed` status renders an error pane with a
/// Retry button that calls `retry_boot`.
#[tauri::command]
pub async fn get_boot_status(state: State<'_, AppState>) -> Result<Value, String> {
    let boot_state = {
        let guard = state
            .boot_state
            .lock()
            .map_err(|e| format!("boot_state mutex poisoned: {e}"))?;
        guard.clone()
    };
    let recent_logs: Vec<String> = {
        let guard = state
            .recent_logs
            .lock()
            .map_err(|e| format!("recent_logs mutex poisoned: {e}"))?;
        guard.iter().cloned().collect()
    };
    let status_str = match boot_state.status {
        BootStatus::Starting => "starting",
        BootStatus::NeedsSetup => "needs-setup",
        BootStatus::NeedsSellerConfig => "needs-seller-config",
        BootStatus::Ready => "ready",
        BootStatus::Failed => "failed",
    };
    Ok(json!({
        "status": status_str,
        "error": boot_state.error,
        "recent_logs": recent_logs,
    }))
}

/// PR-46α / session-62 — relay the SPA's first-run setup wizard
/// payload to the backend's `POST /api/setup-nav-credentials` route.
/// In `NeedsSetup` boot state the backend bypasses Bearer-auth
/// (A170 chicken-and-egg posture); this command forwards the JSON
/// body verbatim and on a 200 response flips the Tauri-side boot
/// state to `Ready` via [`mark_ready_after_setup`] so the SPA's next
/// `get_boot_status` poll picks up the transition seamlessly.
///
/// The body is taken as a generic `Value` (matching the
/// `issue_invoice` posture per A156): the SPA composer owns the
/// snake_case shape; the backend's `SetupNavCredentialsRequest`
/// deserialiser is the type-level pin. Adding a strongly-typed
/// `#[derive(Deserialize)]` here would force a new workspace
/// dependency (`serde` derives) on the Tauri shell — out of scope
/// per CLAUDE.md rule 2 (minimum code, no speculative abstractions).
///
/// Failure modes propagate as the rejected promise (matching the
/// existing `issue_invoice` / `submit_invoice_to_nav` posture):
/// the typed `400` validation body and the `503` not-in-needs-setup
/// body both surface as `Err(String)` to the SPA's inline-error
/// renderer.
#[tauri::command]
pub async fn setup_nav_credentials(app: AppHandle, body: Value) -> Result<Value, String> {
    let state = app.state::<AppState>();
    let response = forward_post(&state, "/api/setup-nav-credentials", body).await?;
    // PR-51 / session-71 — the response body's `state` field carries
    // the backend's post-transition boot state, which is now either
    // `"ready"` (seller.toml already populated) OR
    // `"needs-seller-config"` (the seller-config wizard fires next).
    // Mirror that on the Tauri shell side so the SPA's next
    // `get_boot_status` poll returns the matching snapshot.
    if let Some(token) = response.get("state").and_then(Value::as_str) {
        mark_post_setup_state(&app, token);
    }
    Ok(response)
}

/// PR-51 / session-71 — relay the SPA's seller-config wizard payload
/// to the backend's `POST /api/setup-seller-info` route. Mirrors the
/// `setup_nav_credentials` command's shape exactly: forwards the
/// JSON body verbatim, flips the Tauri-side boot state mirror on
/// success, propagates the typed 400 / 500 error bodies as the
/// rejected promise.
#[tauri::command]
pub async fn setup_seller_info(app: AppHandle, body: Value) -> Result<Value, String> {
    let state = app.state::<AppState>();
    let response = forward_post(&state, "/api/setup-seller-info", body).await?;
    // The seller-config wizard is the last gate; the response's
    // `state` field is always `"ready"`. Flip the mirror so the SPA
    // re-renders the normal app without waiting for the next poll.
    if let Some(token) = response.get("state").and_then(Value::as_str) {
        mark_post_setup_state(&app, token);
    }
    Ok(response)
}

/// PR-53 / session-73 — `GET /api/seller-info`. Used by the SPA's
/// Tenant Settings page to read the saved seller identity (legal
/// name + tax number + EU VAT + address + bank) before the operator
/// decides to edit any of the fields.
#[tauri::command]
pub async fn get_seller_info(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/seller-info", true).await
}

/// PR-53 / session-73 — `GET /api/nav-credentials-status`. Used by
/// the SPA's NAV Credentials settings page to show the four presence
/// rows + the operator-visible login value.
#[tauri::command]
pub async fn get_nav_credentials_status(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/nav-credentials-status", true).await
}

/// PR-53 / session-73 — `POST /api/rotate-nav-credential`. The
/// Settings page POSTs one of these per "Rotate" button click so the
/// operator can update a single secret without re-entering the other
/// three. Errors propagate as the rejected promise.
#[tauri::command]
pub async fn rotate_nav_credential(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/rotate-nav-credential", body).await
}

/// PR-54 / session-74 — `GET /api/partners[?search=]`. The SPA's
/// PartnersList screen calls this on open + on every typeahead
/// keystroke (debounced 200ms client-side). `search` is appended as a
/// query-string only when non-empty so the route's `Option<String>`
/// deserialiser treats absence and empty-string identically.
#[tauri::command]
pub async fn list_partners(
    state: State<'_, AppState>,
    search: Option<String>,
) -> Result<Value, String> {
    let path = match search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(needle) => format!("/api/partners?search={}", urlencode(needle)),
        None => "/api/partners".to_string(),
    };
    forward_get(&state, &path, true).await
}

/// PR-54 / session-74 — `GET /api/partners/:id`. Used by the SPA when
/// an operator clicks "Edit" on a list row OR when a deep-link wants
/// to surface a single partner by id. Returns the full Partner JSON.
#[tauri::command]
pub async fn get_partner(state: State<'_, AppState>, partner_id: String) -> Result<Value, String> {
    validate_partner_id(&partner_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/partners/{partner_id}");
    forward_get(&state, &path, true).await
}

/// PR-54 / session-74 — `POST /api/partners`. PartnerForm modal POSTs
/// the composed inputs body here. Backend returns 201 with the
/// freshly-created Partner (server-minted id + timestamps). Validation
/// failures surface as the typed `{ "error": "validation_failed",
/// "fields": [...] }` 400 body the SPA renders inline per A157.
#[tauri::command]
pub async fn create_partner(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/partners", body).await
}

/// PR-54 / session-74 — `PUT /api/partners/:id`. PartnerForm modal's
/// edit path PUTs the composed inputs body here. Backend returns 200
/// with the updated Partner (bumped `updated_at`). 404 on unknown id;
/// 400 on validation failure (same envelope as create).
#[tauri::command]
pub async fn update_partner(
    state: State<'_, AppState>,
    partner_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_partner_id(&partner_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/partners/{partner_id}");
    forward_put(&state, &path, body).await
}

/// PR-54 / session-74 — `DELETE /api/partners/:id`. PartnerList's
/// per-row Delete button POSTs here (after the inline confirm). The
/// backend soft-deletes the row (kept in the DB for
/// historical-invoice resolution per A182); subsequent GETs surface
/// 404. Returns `null` on the happy path (HTTP 204 → no JSON body).
#[tauri::command]
pub async fn delete_partner(state: State<'_, AppState>, partner_id: String) -> Result<(), String> {
    validate_partner_id(&partner_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/partners/{partner_id}");
    forward_delete(&state, &path).await
}

// ── S427 — quoting_machines master data + lead-time override ──────────
//
// Mirrors the partner CRUD bridge. `machine_id` is the server-minted
// `qcm_<ULID>`; reuse [`validate_partner_id`] for its generic id-shape
// check (`[A-Za-z0-9_-]`, ≤ 64) before it reaches the path.

/// `GET /api/machines` — the Machines master-data list (active rows).
#[tauri::command]
pub async fn list_machines(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/machines", true).await
}

/// `GET /api/machines/:id` — single machine for the edit form.
#[tauri::command]
pub async fn get_machine(state: State<'_, AppState>, machine_id: String) -> Result<Value, String> {
    validate_partner_id(&machine_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/machines/{machine_id}");
    forward_get(&state, &path, true).await
}

/// `POST /api/machines` — create from the form inputs.
#[tauri::command]
pub async fn create_machine(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/machines", body).await
}

/// `PUT /api/machines/:id` — update.
#[tauri::command]
pub async fn update_machine(
    state: State<'_, AppState>,
    machine_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_partner_id(&machine_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/machines/{machine_id}");
    forward_put(&state, &path, body).await
}

/// `DELETE /api/machines/:id` — archive (soft). Returns `null` on 204.
#[tauri::command]
pub async fn archive_machine(state: State<'_, AppState>, machine_id: String) -> Result<(), String> {
    validate_partner_id(&machine_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/machines/{machine_id}");
    forward_delete(&state, &path).await
}

/// `POST /api/quote-pricing-jobs/:quote_id/lead-time-override` — set or
/// clear (`override_days: null`) the operator lead-time override.
#[tauri::command]
pub async fn override_quote_lead_time(
    state: State<'_, AppState>,
    quote_id: String,
    body: Value,
) -> Result<(), String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}/lead-time-override");
    forward_post(&state, &path, body).await.map(|_| ())
}

// ── S428 — margin profiles master data + per-quote margin controls ───
//
// Mirrors the machine CRUD bridge. `profile_id` is the server-minted
// `mp_<ULID>`; reuse [`validate_partner_id`] for its generic id-shape check.

/// `GET /api/margin-profiles` — the Margin Profiles master-data list.
#[tauri::command]
pub async fn list_margin_profiles(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/margin-profiles", true).await
}

/// `GET /api/margin-profiles/:id` — single profile for the edit form.
#[tauri::command]
pub async fn get_margin_profile(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<Value, String> {
    validate_partner_id(&profile_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/margin-profiles/{profile_id}");
    forward_get(&state, &path, true).await
}

/// `POST /api/margin-profiles` — create from the form inputs.
#[tauri::command]
pub async fn create_margin_profile(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/margin-profiles", body).await
}

/// `PUT /api/margin-profiles/:id` — update.
#[tauri::command]
pub async fn update_margin_profile(
    state: State<'_, AppState>,
    profile_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_partner_id(&profile_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/margin-profiles/{profile_id}");
    forward_put(&state, &path, body).await
}

/// `DELETE /api/margin-profiles/:id` — archive (soft). Returns `null` on 204.
#[tauri::command]
pub async fn archive_margin_profile(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    validate_partner_id(&profile_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/margin-profiles/{profile_id}");
    forward_delete(&state, &path).await
}

/// `POST /api/quote-pricing-jobs/:quote_id/buyer-partner` — assign (or
/// clear, `partner_id: null`) the buyer partner whose customer_type drives
/// the margin profile; re-prices the job.
#[tauri::command]
pub async fn set_quote_buyer_partner(
    state: State<'_, AppState>,
    quote_id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}/buyer-partner");
    forward_post(&state, &path, body).await
}

/// `POST /api/quote-pricing-jobs/:quote_id/margin-override` — set or clear
/// (`margin_pct: null`) the operator margin override; re-prices the job. A
/// below-floor override without `confirm_below_floor: true` returns 409.
#[tauri::command]
pub async fn override_quote_margin(
    state: State<'_, AppState>,
    quote_id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}/margin-override");
    forward_post(&state, &path, body).await
}

/// S2 / ADR-0094 Gap 1 — set/clear the operator stock-form override (kind +
/// dims) and re-price the job in place. Forwards the `{ kind, od_mm, id_mm,
/// length_mm }` body to the HTTPS route.
#[tauri::command]
pub async fn set_quote_stock_form(
    state: State<'_, AppState>,
    quote_id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}/stock-form");
    forward_post(&state, &path, body).await
}

/// S6 / ADR-0094 Gap 3 — set/clear the operator gear ops for a quote and
/// re-price in place. Forwards the `{ gears: [...] }` body to the HTTPS route.
#[tauri::command]
pub async fn set_quote_gear_ops(
    state: State<'_, AppState>,
    quote_id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}/gear-ops");
    forward_post(&state, &path, body).await
}

/// T5 / ADR-0097 Part 2 — set/clear the operator's per-job tolerance (overall
/// spec + per-critical-feature callouts) and re-price in place. Forwards the
/// `{ overall, critical_features }` body to the HTTPS route.
#[tauri::command]
pub async fn set_quote_tolerance(
    state: State<'_, AppState>,
    quote_id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}/tolerance");
    forward_post(&state, &path, body).await
}

// ── S431 — Approved Vendor List (AVL) master data + screening + PO-gate ──
//
// Mirrors the machine CRUD bridge. `vendor_id` is the server-minted
// `avl_<ULID>`; reuse [`validate_partner_id`] for its generic id-shape check.

/// `GET /api/avl-vendors` — the AVL master-data list.
#[tauri::command]
pub async fn list_avl_vendors(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/avl-vendors", true).await
}

/// `GET /api/avl-vendors/:id` — single vendor for the edit form.
#[tauri::command]
pub async fn get_avl_vendor(
    state: State<'_, AppState>,
    vendor_id: String,
) -> Result<Value, String> {
    validate_partner_id(&vendor_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/avl-vendors/{vendor_id}");
    forward_get(&state, &path, true).await
}

/// `POST /api/avl-vendors` — create from the form inputs.
#[tauri::command]
pub async fn create_avl_vendor(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/avl-vendors", body).await
}

/// `PUT /api/avl-vendors/:id` — edit categories / until / notes.
#[tauri::command]
pub async fn update_avl_vendor(
    state: State<'_, AppState>,
    vendor_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_partner_id(&vendor_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/avl-vendors/{vendor_id}");
    forward_put(&state, &path, body).await
}

/// `POST /api/avl-vendors/:id/status` — change approval status (or revoke).
#[tauri::command]
pub async fn set_avl_vendor_status(
    state: State<'_, AppState>,
    vendor_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_partner_id(&vendor_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/avl-vendors/{vendor_id}/status");
    forward_post(&state, &path, body).await
}

/// `POST /api/avl-vendors/:id/screen` — record a (mock) screening.
#[tauri::command]
pub async fn screen_avl_vendor(
    state: State<'_, AppState>,
    vendor_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_partner_id(&vendor_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/avl-vendors/{vendor_id}/screen");
    forward_post(&state, &path, body).await
}

/// `POST /api/avl-po-check` — the refuse-at-point-of-use PO gate.
#[tauri::command]
pub async fn avl_po_check(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/avl-po-check", body).await
}

// ── S433 — multi-tenant CRUD + switcher ──────────────────────────────

/// `GET /api/tenants` — every tenant + the running indicator.
#[tauri::command]
pub async fn list_tenants(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/tenants", true).await
}

/// `POST /api/dap/mock-login` — S441 structural stub. Runs the mock DÁP
/// transport server-side and returns a synthetic identity.
#[tauri::command]
pub async fn dap_mock_login(state: State<'_, AppState>) -> Result<Value, String> {
    forward_post(&state, "/api/dap/mock-login", serde_json::json!({})).await
}

/// `POST /api/tenants` — provision a new tenant. Body is
/// `{slug, display_name}`.
#[tauri::command]
pub async fn create_tenant(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/tenants", body).await
}

/// `POST /api/tenants/:slug/switch` — request a restart-based switch.
/// The backend writes the `next_tenant` hint + a `TenantSwitchRequested`
/// audit row and acks; we then gracefully drain + re-spawn the backend so
/// the next boot consumes the hint and comes up as `slug`
/// ([[trust-code-not-operator]] — restart, never live swap). The re-spawn
/// runs on the Tauri runtime so this command returns the ack immediately
/// and the SPA can show a "switching…" state.
#[tauri::command]
pub async fn switch_tenant(
    app: AppHandle,
    state: State<'_, AppState>,
    slug: String,
) -> Result<Value, String> {
    let path = format!("/api/tenants/{slug}/switch");
    let ack = forward_post(&state, &path, Value::Null).await?;
    tauri::async_runtime::spawn(async move {
        crate::restart_backend_after_switch(app).await;
    });
    Ok(ack)
}

/// `POST /api/tenants/:slug/archive` — soft-delete (backend refuses the
/// running tenant + the only-Active tenant).
#[tauri::command]
pub async fn archive_tenant(state: State<'_, AppState>, slug: String) -> Result<Value, String> {
    let path = format!("/api/tenants/{slug}/archive");
    forward_post(&state, &path, Value::Null).await
}

/// `POST /api/tenants/:slug/restore` — flip Archived → Active.
#[tauri::command]
pub async fn restore_tenant(state: State<'_, AppState>, slug: String) -> Result<Value, String> {
    let path = format!("/api/tenants/{slug}/restore");
    forward_post(&state, &path, Value::Null).await
}

/// S434 — `POST /api/tenants/:slug/toggle-nav` — flip a tenant's
/// NAV-synchron flag. Body is `{ "enabled": bool }`. Takes effect on that
/// tenant's next boot.
#[tauri::command]
pub async fn toggle_tenant_nav(
    state: State<'_, AppState>,
    slug: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/tenants/{slug}/toggle-nav");
    forward_post(&state, &path, body).await
}

/// S434 — `POST /api/tenants/hide-demo` — set the operator's "hide demo
/// from the default view" preference. Body is `{ "hide": bool }`.
#[tauri::command]
pub async fn set_hide_demo(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/tenants/hide-demo", body).await
}

// ── S257 / PR-246 — Settings → Adapters CRUD ─────────────────────────

/// `GET /api/adapters` — list persisted adapters joined with live
/// health. Backs the Settings → Adapters page list.
#[tauri::command]
pub async fn list_adapters(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/adapters", true).await
}

/// `POST /api/adapters` — add an adapter (starts immediately, no
/// restart). Body is the typed `AddAdapterInput`.
#[tauri::command]
pub async fn create_adapter(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/adapters", body).await
}

/// `PUT /api/adapters/:id` — edit an adapter (hot restart in place).
/// `:id` is the server-minted adapter_id.
#[tauri::command]
pub async fn update_adapter(
    state: State<'_, AppState>,
    adapter_id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/adapters/{adapter_id}");
    forward_put(&state, &path, body).await
}

/// `DELETE /api/adapters/:id` — stop + deregister + drop the TOML row.
#[tauri::command]
pub async fn delete_adapter(state: State<'_, AppState>, adapter_id: String) -> Result<(), String> {
    let path = format!("/api/adapters/{adapter_id}");
    forward_delete(&state, &path).await
}

// ── S266 / PR-255 — Settings → Material Catalogue CRUD ──────────────

/// `GET /api/quoting-materials` — list the material catalogue + the
/// storefront-push status. Backs the Settings → Material Catalogue page.
#[tauri::command]
pub async fn list_quoting_materials(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quoting-materials", true).await
}

/// `POST /api/quoting-materials` — add a grade. Body is the typed
/// `MaterialInputs`; validation failures surface as the
/// `{ "error": "validation_failed", "fields": [...] }` envelope.
#[tauri::command]
pub async fn create_quoting_material(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/quoting-materials", body).await
}

/// `PUT /api/quoting-materials/:grade` — edit a grade in place. The PK
/// `grade` is immutable; it is URL-encoded into the path.
#[tauri::command]
pub async fn update_quoting_material(
    state: State<'_, AppState>,
    grade: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quoting-materials/{}", urlencode(&grade));
    forward_put(&state, &path, body).await
}

/// `DELETE /api/quoting-materials/:grade` — remove a grade (hard delete).
#[tauri::command]
pub async fn delete_quoting_material(
    state: State<'_, AppState>,
    grade: String,
) -> Result<(), String> {
    let path = format!("/api/quoting-materials/{}", urlencode(&grade));
    forward_delete(&state, &path).await
}

/// S289 / PR-270 — operator-clicked "Test catalogue push" on Settings →
/// Material Catalogue. POSTs to `/api/quoting-materials/test-push` which
/// performs one push using the current storefront credential snapshot
/// and returns the typed outcome (succeeded / failed + error_class +
/// pushed_count). No body — the route reads everything from `AppState`.
#[tauri::command]
pub async fn test_catalogue_push(state: State<'_, AppState>) -> Result<Value, String> {
    forward_post(
        &state,
        "/api/quoting-materials/test-push",
        Value::Object(serde_json::Map::new()),
    )
    .await
}

// ── S267 / PR-256 — quoting tunables CRUD ───────────────────────────

#[tauri::command]
pub async fn list_complexity_rules(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quoting-complexity-rules", true).await
}

#[tauri::command]
pub async fn create_complexity_rule(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/quoting-complexity-rules", body).await
}

#[tauri::command]
pub async fn update_complexity_rule(
    state: State<'_, AppState>,
    id: String,
    body: Value,
) -> Result<Value, String> {
    // S410 — `id` is now an app-minted prefixed ULID, not an integer.
    let path = format!("/api/quoting-complexity-rules/{}", urlencode(&id));
    forward_put(&state, &path, body).await
}

#[tauri::command]
pub async fn delete_complexity_rule(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let path = format!("/api/quoting-complexity-rules/{}", urlencode(&id));
    forward_delete(&state, &path).await
}

#[tauri::command]
pub async fn list_tolerance_multipliers(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quoting-tolerance-multipliers", true).await
}

#[tauri::command]
pub async fn update_tolerance_multiplier(
    state: State<'_, AppState>,
    range: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quoting-tolerance-multipliers/{}", urlencode(&range));
    forward_put(&state, &path, body).await
}

#[tauri::command]
pub async fn get_quoting_parameters(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quoting-parameters", true).await
}

#[tauri::command]
pub async fn update_quoting_parameters(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_put(&state, "/api/quoting-parameters", body).await
}

#[tauri::command]
pub async fn list_stock_adjustments(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quoting-stock-adjustments", true).await
}

#[tauri::command]
pub async fn create_stock_adjustment(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/quoting-stock-adjustments", body).await
}

#[tauri::command]
pub async fn update_stock_adjustment(
    state: State<'_, AppState>,
    id: String,
    body: Value,
) -> Result<Value, String> {
    // S410 — `id` is now an app-minted prefixed ULID, not an integer.
    let path = format!("/api/quoting-stock-adjustments/{}", urlencode(&id));
    forward_put(&state, &path, body).await
}

#[tauri::command]
pub async fn delete_stock_adjustment(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let path = format!("/api/quoting-stock-adjustments/{}", urlencode(&id));
    forward_delete(&state, &path).await
}

// ── S4 / ADR-0094 Gap 2 — quoting_machine_rates CRUD bridge ──────────

#[tauri::command]
pub async fn list_machine_rates(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quoting-machine-rates", true).await
}

#[tauri::command]
pub async fn create_machine_rate(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/quoting-machine-rates", body).await
}

#[tauri::command]
pub async fn update_machine_rate(
    state: State<'_, AppState>,
    id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quoting-machine-rates/{}", urlencode(&id));
    forward_put(&state, &path, body).await
}

#[tauri::command]
pub async fn delete_machine_rate(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let path = format!("/api/quoting-machine-rates/{}", urlencode(&id));
    forward_delete(&state, &path).await
}

// ── S6 / ADR-0094 Gap 3 — quoting_gear_processes CRUD bridge ─────────

#[tauri::command]
pub async fn list_gear_processes(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quoting-gear-processes", true).await
}

#[tauri::command]
pub async fn create_gear_process(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/quoting-gear-processes", body).await
}

#[tauri::command]
pub async fn update_gear_process(
    state: State<'_, AppState>,
    id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quoting-gear-processes/{}", urlencode(&id));
    forward_put(&state, &path, body).await
}

#[tauri::command]
pub async fn delete_gear_process(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let path = format!("/api/quoting-gear-processes/{}", urlencode(&id));
    forward_delete(&state, &path).await
}

// ── ADR-0129 P1b — CNC programs bridge ───────────────────────────────
// Thin forwarders to the `/api/cam` routes. Every route is Defense-gated in
// serve.rs (403 on Portable) and the release ceremony runs there; nothing is
// decided here.

#[tauri::command]
pub async fn cam_machine(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/cam/machine", true).await
}

#[tauri::command]
pub async fn list_cam_programs(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/cam/programs", true).await
}

#[tauri::command]
pub async fn get_cam_program(state: State<'_, AppState>, id: String) -> Result<Value, String> {
    let path = format!("/api/cam/programs/{}", urlencode(&id));
    forward_get(&state, &path, true).await
}

/// `program.nc` bytes, re-hashed server-side on read.
#[tauri::command]
pub async fn download_cam_program(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<u8>, String> {
    let path = format!("/api/cam/programs/{}/program.nc", urlencode(&id));
    forward_get_bytes(&state, &path).await
}

#[tauri::command]
pub async fn generate_cam_program(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/cam/programs", body).await
}

// ADR-0129 P2a — the tool library.

#[tauri::command]
pub async fn list_cam_tools(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/cam/tools", true).await
}

/// Create (`id` absent) or update a tool. Tools are never deleted.
#[tauri::command]
pub async fn save_cam_tool(
    state: State<'_, AppState>,
    id: Option<String>,
    body: Value,
) -> Result<Value, String> {
    match id {
        Some(id) => {
            let path = format!("/api/cam/tools/{}", urlencode(&id));
            forward_put(&state, &path, body).await
        }
        None => forward_post(&state, "/api/cam/tools", body).await,
    }
}

/// One ceremony step: `dry-run`, `release`, `first-article` or `withdraw`.
#[tauri::command]
pub async fn cam_program_step(
    state: State<'_, AppState>,
    id: String,
    step: String,
    body: Value,
) -> Result<Value, String> {
    if !matches!(
        step.as_str(),
        "dry-run" | "release" | "first-article" | "withdraw"
    ) {
        return Err(format!("unknown CNC program step {step}"));
    }
    let path = format!("/api/cam/programs/{}/{step}", urlencode(&id));
    forward_post(&state, &path, body).await
}

// ── ADR-0112 Part C (D-19 C2) — quoting_drilling_rates CRUD bridge ───
// Thin HTTPS forwarders to the serve.rs routes, which are Defense-gated: a
// Portable build's routes answer 403, and forward_* surfaces that to the SPA
// so the drilling-rates screen can show a "Defense-only" state instead of an
// editable table.

#[tauri::command]
pub async fn list_drilling_rates(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quoting-drilling-rates", true).await
}

#[tauri::command]
pub async fn create_drilling_rate(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/quoting-drilling-rates", body).await
}

#[tauri::command]
pub async fn update_drilling_rate(
    state: State<'_, AppState>,
    id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quoting-drilling-rates/{}", urlencode(&id));
    forward_put(&state, &path, body).await
}

#[tauri::command]
pub async fn delete_drilling_rate(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let path = format!("/api/quoting-drilling-rates/{}", urlencode(&id));
    forward_delete(&state, &path).await
}

// ── T5 / ADR-0097 Part 2 — quoting_tolerance_cost_rates CRUD bridge ──
// Mirrors the machine-rate / gear-process bridges: thin HTTPS forwarders to
// the serve.rs routes (which carry the auth/tenant/audit + the T4 handlers).

#[tauri::command]
pub async fn list_tolerance_cost_rates(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quoting-tolerance-cost-rates", true).await
}

#[tauri::command]
pub async fn create_tolerance_cost_rate(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/quoting-tolerance-cost-rates", body).await
}

#[tauri::command]
pub async fn update_tolerance_cost_rate(
    state: State<'_, AppState>,
    id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quoting-tolerance-cost-rates/{}", urlencode(&id));
    forward_put(&state, &path, body).await
}

#[tauri::command]
pub async fn delete_tolerance_cost_rate(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let path = format!("/api/quoting-tolerance-cost-rates/{}", urlencode(&id));
    forward_delete(&state, &path).await
}

// ── S273 / PR-262 / ADR-0069 — Inventory Balances (material-side) ───

/// `GET /api/inventory-balances` — list every `(material_grade, on_hand,
/// reserved, committed, consumed, available, uom, last_updated)` row
/// for the operator's tenant. Read-only in v1; writes happen inside
/// the DEAL saga (`committed +=`) and the future workshop-completion
/// hook (`consumed +=`).
#[tauri::command]
pub async fn list_inventory_balances(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/inventory-balances", true).await
}

/// S432 — `POST /api/inventory-balances/:grade/heat-lot` — stamp the heat
/// lot (+ optional mill-test-report URL) on a grade's balance row. The
/// grade is URL-encoded into the path (a grade may carry a space, e.g.
/// "Inconel 718"). The backend re-validates the lot/url authoritatively.
#[tauri::command]
pub async fn assign_heat_lot(
    state: State<'_, AppState>,
    grade: String,
    heat_lot_number: String,
    mill_test_report_url: Option<String>,
) -> Result<Value, String> {
    let path = format!("/api/inventory-balances/{}/heat-lot", urlencode(&grade));
    let body = serde_json::json!({
        "heat_lot_number": heat_lot_number,
        "mill_test_report_url": mill_test_report_url,
    });
    forward_post(&state, &path, body).await
}

/// S432 — `GET /api/material-traceability?material_id=…|heat_lot=…` — the
/// operator-facing chain-of-custody report. Exactly one of the two params
/// is `Some`; its value is URL-encoded into the query string.
#[tauri::command]
pub async fn material_traceability(
    state: State<'_, AppState>,
    material_id: Option<String>,
    heat_lot: Option<String>,
) -> Result<Value, String> {
    let mut params: Vec<String> = Vec::new();
    if let Some(s) = material_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params.push(format!("material_id={}", urlencode(s)));
    }
    if let Some(s) = heat_lot.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("heat_lot={}", urlencode(s)));
    }
    let path = if params.is_empty() {
        "/api/material-traceability".to_string()
    } else {
        format!("/api/material-traceability?{}", params.join("&"))
    };
    forward_get(&state, &path, true).await
}

// ── D-11 — material reservation FSM + certificate capture ───────────
//
// Thin bridges over the operator routes: the backend re-validates every
// input authoritatively (quantity vs on-hand, the reservation state
// machine, the cert kind/URL) and appends the audit kind in-tx. The
// grade / reservation id are URL-encoded into the path (a grade may
// carry a space, e.g. "Inconel 718").

/// D-11 — `POST /api/inventory-balances/:grade/reserve` — soft-earmark
/// `qty` of a grade against a quote (defaults to `manual`). `qty_unit_kind`
/// is `kg` when omitted.
#[tauri::command]
pub async fn reserve_material(
    state: State<'_, AppState>,
    grade: String,
    qty: f64,
    qty_unit_kind: Option<String>,
    quote_id: Option<String>,
) -> Result<Value, String> {
    let path = format!("/api/inventory-balances/{}/reserve", urlencode(&grade));
    let body = serde_json::json!({
        "qty": qty,
        "qty_unit_kind": qty_unit_kind,
        "quote_id": quote_id,
    });
    forward_post(&state, &path, body).await
}

/// D-11 — `POST /api/inventory-reservations/:id/release` — return an
/// earmark to the pool with an optional operator reason.
#[tauri::command]
pub async fn release_reservation(
    state: State<'_, AppState>,
    reservation_id: String,
    reason: Option<String>,
) -> Result<Value, String> {
    let path = format!(
        "/api/inventory-reservations/{}/release",
        urlencode(&reservation_id)
    );
    let body = serde_json::json!({ "reason": reason });
    forward_post(&state, &path, body).await
}

/// D-11 — `POST /api/inventory-reservations/:id/consume` — physically
/// draw a reserved earmark down out of stock.
#[tauri::command]
pub async fn consume_reservation(
    state: State<'_, AppState>,
    reservation_id: String,
) -> Result<Value, String> {
    let path = format!(
        "/api/inventory-reservations/{}/consume",
        urlencode(&reservation_id)
    );
    forward_post(&state, &path, Value::Null).await
}

/// D-11 — `POST /api/inventory-balances/:grade/certs` — file a material
/// certificate (`mill_cert` / `cofa` / `heat_treatment`) as a validated
/// URL reference, optionally bound to a lot.
#[tauri::command]
pub async fn attach_material_cert(
    state: State<'_, AppState>,
    grade: String,
    cert_kind: String,
    cert_url: String,
    lot_id: Option<String>,
) -> Result<Value, String> {
    let path = format!("/api/inventory-balances/{}/certs", urlencode(&grade));
    let body = serde_json::json!({
        "cert_kind": cert_kind,
        "cert_url": cert_url,
        "lot_id": lot_id,
    });
    forward_post(&state, &path, body).await
}

/// D-11 — `GET /api/inventory-balances/:grade/certs` — the certificates
/// filed on a grade, newest first.
#[tauri::command]
pub async fn list_material_certs(
    state: State<'_, AppState>,
    grade: String,
) -> Result<Value, String> {
    let path = format!("/api/inventory-balances/{}/certs", urlencode(&grade));
    forward_get(&state, &path, true).await
}

// ── D-09 — DFARS 252.204-7012 cyber-incident intake ─────────────────

/// D-09 — `POST /api/cyber-incidents` — declare a detected cyber incident.
/// The backend re-validates `severity` / `detection_source` and computes the
/// 72-hour DoD reporting deadline authoritatively; `operator_user_id` is taken
/// from the session server-side, never sent from here.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn record_cyber_incident(
    state: State<'_, AppState>,
    severity: String,
    scope_description: String,
    detection_source: String,
    detected_at_ms: Option<i64>,
    cdi_affected: bool,
    cui_affected: bool,
    ocs_affected: bool,
    exfiltration_suspected: bool,
    affected_systems: Vec<String>,
    mitigation_notes: Option<String>,
) -> Result<Value, String> {
    let body = json!({
        "severity": severity,
        "scope_description": scope_description,
        "detection_source": detection_source,
        "detected_at_ms": detected_at_ms,
        "cdi_affected": cdi_affected,
        "cui_affected": cui_affected,
        "ocs_affected": ocs_affected,
        "exfiltration_suspected": exfiltration_suspected,
        "affected_systems": affected_systems,
        "mitigation_notes": mitigation_notes,
    });
    forward_post(&state, "/api/cyber-incidents", body).await
}

// ── D-08 — CUI marking + access-event trail (on a product) ──────────

/// D-08 — `POST /api/products/:id/cui-marking` — apply a CUI/classification
/// marking to a product. The backend re-validates the band/category/
/// dissemination and renders the DoD banner authoritatively; a bad value is a
/// 400, a missing product a 404.
#[tauri::command]
pub async fn apply_product_cui_marking(
    state: State<'_, AppState>,
    product_id: String,
    band: String,
    category: Option<String>,
    dissemination: Vec<String>,
) -> Result<Value, String> {
    let path = format!("/api/products/{}/cui-marking", urlencode(&product_id));
    let body = json!({
        "band": band,
        "category": category,
        "dissemination": dissemination,
    });
    forward_post(&state, &path, body).await
}

/// D-08 — `GET /api/products/:id/cui-marking` — the product's marking (the
/// backend records a CUI access GRANT when one exists). Response is
/// `{ "marking": <record|null> }`.
#[tauri::command]
pub async fn get_product_cui_marking(
    state: State<'_, AppState>,
    product_id: String,
) -> Result<Value, String> {
    let path = format!("/api/products/{}/cui-marking", urlencode(&product_id));
    forward_get(&state, &path, true).await
}

// ── D-10 — DPAS priority-rating assignment ──────────────────────────

/// D-10 — `POST /api/partners/:id/dpas-rating` — assign a supplier's DPAS
/// priority rating (e.g. `"DO-A1"`). The backend validates + renders the
/// rating and fires `supplier.dpas_priority_set`; a bad rating is a 400, a
/// missing partner a 404.
#[tauri::command]
pub async fn set_partner_dpas_rating(
    state: State<'_, AppState>,
    partner_id: String,
    dpas_rating: String,
) -> Result<Value, String> {
    let path = format!("/api/partners/{}/dpas-rating", urlencode(&partner_id));
    let body = json!({ "dpas_rating": dpas_rating });
    forward_post(&state, &path, body).await
}

// ── D-15 — the 21 CFR Part 11 e-signature ceremony ──────────────────

/// D-15 — `POST /api/e-signature` — apply an electronic signature to a record
/// under the operator's registered digital identity. The signer id + algorithm
/// + timestamp are produced by the DigitalIdProvider server-side, never sent
/// from here; a bad target is a 400.
#[tauri::command]
pub async fn apply_signature(
    state: State<'_, AppState>,
    signed_record_kind: String,
    signed_record_id: String,
) -> Result<Value, String> {
    let body = json!({
        "signed_record_kind": signed_record_kind,
        "signed_record_id": signed_record_id,
    });
    forward_post(&state, "/api/e-signature", body).await
}

// ── PR-172 — notes-history typeahead source ─────────────────────────

/// PR-172 — `GET /api/notes-history?scope=line|invoice|storno`. Used
/// by the SPA's NotesAutocomplete typeahead on three textareas
/// (per-line note, per-invoice note, storno reason). `scope` is
/// required; `limit` is optional and clamped backend-side.
#[tauri::command]
pub async fn list_notes_history(
    state: State<'_, AppState>,
    scope: String,
    limit: Option<usize>,
) -> Result<Value, String> {
    let mut path = format!("/api/notes-history?scope={}", urlencode(&scope));
    if let Some(n) = limit {
        path.push_str(&format!("&limit={n}"));
    }
    forward_get(&state, &path, true).await
}

// ── PR-91 — product CRUD ────────────────────────────────────────────

/// PR-91 — `GET /api/products[?search=]`. The SPA's ProductsList
/// screen calls this on open. `search` is appended as a query-string
/// only when non-empty (mirrors `list_partners`).
#[tauri::command]
pub async fn list_products(
    state: State<'_, AppState>,
    search: Option<String>,
) -> Result<Value, String> {
    let path = match search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(needle) => format!("/api/products?search={}", urlencode(needle)),
        None => "/api/products".to_string(),
    };
    forward_get(&state, &path, true).await
}

/// PR-91 — `GET /api/products/:id`.
#[tauri::command]
pub async fn get_product(state: State<'_, AppState>, product_id: String) -> Result<Value, String> {
    validate_product_id(&product_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/products/{product_id}");
    forward_get(&state, &path, true).await
}

/// PR-91 — `POST /api/products`. ProductForm modal POSTs the composed
/// inputs body. Validation failures surface as the typed
/// `{ "error": "validation_failed", "fields": [...] }` envelope, same
/// A157 shape Partners uses.
#[tauri::command]
pub async fn create_product(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/products", body).await
}

/// PR-91 — `PUT /api/products/:id`.
#[tauri::command]
pub async fn update_product(
    state: State<'_, AppState>,
    product_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_product_id(&product_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/products/{product_id}");
    forward_put(&state, &path, body).await
}

/// PR-91 — `DELETE /api/products/:id`. Soft-delete; the row stays in
/// the DB so future invoice-line lookups can still resolve product
/// references (when the line-editor integration lands).
#[tauri::command]
pub async fn delete_product(state: State<'_, AppState>, product_id: String) -> Result<(), String> {
    validate_product_id(&product_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/products/{product_id}");
    forward_delete(&state, &path).await
}

// ── S231 / PR-227 / ADR-0061 — Inventory v1 SPA bridge ──────────────

/// S231 — `GET /api/products/:id/stock-movements?limit=&offset=`. The
/// ProductDetail Stock-movements tab reads here. Pagination params
/// are forwarded transparently; the backend caps `limit` at 500
/// per [[trust-code-not-operator]].
#[tauri::command]
pub async fn list_stock_movements(
    state: State<'_, AppState>,
    product_id: String,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Value, String> {
    validate_product_id(&product_id).map_err(|e| format!("{e:#}"))?;
    let mut path = format!("/api/products/{product_id}/stock-movements?");
    if let Some(n) = limit {
        path.push_str(&format!("limit={n}&"));
    }
    if let Some(n) = offset {
        path.push_str(&format!("offset={n}"));
    }
    forward_get(&state, &path, true).await
}

/// S231 — `POST /api/products/:id/stock-movements`. The manual
/// adjustment form on ProductDetail submits one
/// `{ qty_delta, reason, idempotency_key, notes? }` row here. The
/// route layer enforces the reason-sign matrix + the
/// "Receipt | Adjustment | Scrap only" closed vocab per ADR-0061 §6.
#[tauri::command]
pub async fn create_stock_movement(
    state: State<'_, AppState>,
    product_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_product_id(&product_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/products/{product_id}/stock-movements");
    forward_post(&state, &path, body).await
}

/// S231 — `GET /api/products/low-stock`. The dashboard's "N products
/// below min stock" chip + the products-list red-badge filter both
/// read here. ADR-0061 §3's virtual view; no parameters.
#[tauri::command]
pub async fn list_low_stock_products(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/products/low-stock", true).await
}

// ── S232 / PR-228 / ADR-0062 — Work Orders v1 SPA bridge ────────────

/// S232 — `GET /api/work-orders[?state=&limit=&offset=]`. The
/// WorkOrderList screen reads here; state filter is a closed-vocab
/// `WorkOrderState` storage string (created/released/in_progress/
/// completed/cancelled/on_hold).
#[tauri::command]
pub async fn list_work_orders(
    state: State<'_, AppState>,
    state_filter: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Value, String> {
    let mut path = String::from("/api/work-orders?");
    if let Some(s) = state_filter {
        path.push_str(&format!("state={s}&"));
    }
    if let Some(n) = limit {
        path.push_str(&format!("limit={n}&"));
    }
    if let Some(n) = offset {
        path.push_str(&format!("offset={n}"));
    }
    forward_get(&state, &path, true).await
}

/// S232 — `POST /api/work-orders`. The "+ New work order" form on the
/// WorkOrderList submits here. Body shape mirrors the backend
/// `CreateWorkOrderBody`.
#[tauri::command]
pub async fn create_work_order(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/work-orders", body).await
}

/// S232 — `GET /api/work-orders/:id`. The WorkOrderDetail screen reads
/// here; response carries the WO + routing-ops + active BOM snapshot.
#[tauri::command]
pub async fn get_work_order(state: State<'_, AppState>, wo_id: String) -> Result<Value, String> {
    validate_wo_id(&wo_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/work-orders/{wo_id}");
    forward_get(&state, &path, true).await
}

/// S232 — `POST /api/work-orders/:id/transitions`. The state-aware
/// action buttons (Release / Start / Complete / Cancel / Hold /
/// Resume) on WorkOrderDetail POST here. Body shape:
/// `{ action, reason?, idempotency_key }`. The SPA NEVER supplies
/// `source_event_id` — only adapter event handlers (future) may, per
/// ADR-0062 invariant 7.
#[tauri::command]
pub async fn transition_work_order(
    state: State<'_, AppState>,
    wo_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_wo_id(&wo_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/work-orders/{wo_id}/transitions");
    forward_post(&state, &path, body).await
}

/// S438 — `POST /api/work-orders/:id/mark-parts`. The Mark Parts modal on a
/// Completed defense/aerospace WO POSTs `{ serials: [".." | ""] }` (one
/// optional serial per unit). The part UID + DataMatrix payload are minted
/// server-side. Response carries the recorded `part_marks`.
#[tauri::command]
pub async fn mark_parts(
    state: State<'_, AppState>,
    wo_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_wo_id(&wo_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/work-orders/{wo_id}/mark-parts");
    forward_post(&state, &path, body).await
}

/// S438 — `GET /api/part-traceability?part_uid=…|customer_id=…`. The Part UID
/// Lookup section of the Material Traceability tab reads here. Exactly one of
/// the two params is `Some`; its value is URL-encoded into the query string.
#[tauri::command]
pub async fn part_traceability(
    state: State<'_, AppState>,
    part_uid: Option<String>,
    customer_id: Option<String>,
) -> Result<Value, String> {
    let mut params: Vec<String> = Vec::new();
    if let Some(s) = part_uid.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("part_uid={}", urlencode(s)));
    }
    if let Some(s) = customer_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params.push(format!("customer_id={}", urlencode(s)));
    }
    let path = if params.is_empty() {
        "/api/part-traceability".to_string()
    } else {
        format!("/api/part-traceability?{}", params.join("&"))
    };
    forward_get(&state, &path, true).await
}

// ── S439 (ADR-0090) — Quality: NCR + CAPA commands ───────────────────

/// S439 — defence-in-depth validator for `ncr_<ULID>` / `capa_<ULID>` ids on
/// the quality routes. Same ASCII-safe charset as `validate_wo_id`.
fn validate_quality_id(s: &str) -> anyhow::Result<()> {
    if s.is_empty() {
        anyhow::bail!("id is empty");
    }
    if s.len() > 64 {
        anyhow::bail!("id length {} exceeds 64", s.len());
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        anyhow::bail!("id `{s}` contains characters outside [A-Za-z0-9_-]");
    }
    Ok(())
}

/// S439 — `GET /api/ncrs` (NCR list). Optional filter facets are URL-encoded
/// here; an absent/blank facet is omitted. The backend scans + filters in Rust.
#[tauri::command]
pub async fn list_ncrs(
    state: State<'_, AppState>,
    state_filter: Option<String>,
    severity: Option<String>,
    from: Option<String>,
    to: Option<String>,
    part_uid: Option<String>,
) -> Result<Value, String> {
    let mut params: Vec<String> = Vec::new();
    let mut push = |k: &str, v: &Option<String>| {
        if let Some(s) = v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            params.push(format!("{k}={}", urlencode(s)));
        }
    };
    push("state", &state_filter);
    push("severity", &severity);
    push("from", &from);
    push("to", &to);
    push("part_uid", &part_uid);
    let path = if params.is_empty() {
        "/api/ncrs".to_string()
    } else {
        format!("/api/ncrs?{}", params.join("&"))
    };
    forward_get(&state, &path, true).await
}

/// S439 — `POST /api/ncrs` (create NCR). Body carries severity + category +
/// description + affected arrays + optional base64 photos.
#[tauri::command]
pub async fn create_ncr(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/ncrs", body).await
}

/// S439 — `GET /api/ncrs/:id` (NCR detail: transitions + linked CAPAs).
#[tauri::command]
pub async fn get_ncr(state: State<'_, AppState>, ncr_id: String) -> Result<Value, String> {
    validate_quality_id(&ncr_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/ncrs/{ncr_id}");
    forward_get(&state, &path, true).await
}

/// ADR-0090 round 7 / ADR-0199 residual 20 — `POST /api/ncrs/:id/shipment-waiver`.
/// Body: `{ work_order_id, reason }`. The audited management sign-off that
/// releases ONE NCR for ONE work order; scoped, hash-chained, never a wildcard.
#[tauri::command]
pub async fn grant_ncr_shipment_waiver(
    state: State<'_, AppState>,
    ncr_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_quality_id(&ncr_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/ncrs/{ncr_id}/shipment-waiver");
    forward_post(&state, &path, body).await
}

/// ADR-0128 — `POST /api/ncr-shipment-waivers/:id/revoke`. Body: `{ reason }`.
/// TERMINAL: the waiver it names never disarms the shipment belt again, and
/// re-permitting takes a NEW waiver.
///
/// The id here is a `wvr_<ULID>`, not an `ncr_`/`capa_` id, so
/// `validate_quality_id` does not apply — the server resolves and refuses an
/// unknown waiver, and a client-side shape check here would only duplicate a
/// rule that has to live there anyway.
#[tauri::command]
pub async fn revoke_ncr_shipment_waiver(
    state: State<'_, AppState>,
    waiver_id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/ncr-shipment-waivers/{waiver_id}/revoke");
    forward_post(&state, &path, body).await
}

/// S439 — `POST /api/ncrs/:id/transition`. Body: `{ to_state, note? }`.
#[tauri::command]
pub async fn transition_ncr(
    state: State<'_, AppState>,
    ncr_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_quality_id(&ncr_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/ncrs/{ncr_id}/transition");
    forward_post(&state, &path, body).await
}

/// S439 — `POST /api/ncrs/:id/capas` (create CAPA for an NCR).
#[tauri::command]
pub async fn create_capa(
    state: State<'_, AppState>,
    ncr_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_quality_id(&ncr_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/ncrs/{ncr_id}/capas");
    forward_post(&state, &path, body).await
}

/// S439 — `POST /api/capas/:id/approve`.
#[tauri::command]
pub async fn approve_capa(state: State<'_, AppState>, capa_id: String) -> Result<Value, String> {
    validate_quality_id(&capa_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/capas/{capa_id}/approve");
    forward_post(&state, &path, Value::Null).await
}

/// S439 — `POST /api/capas/:id/review`. Body: `{ verdict, comment? }`.
#[tauri::command]
pub async fn review_capa(
    state: State<'_, AppState>,
    capa_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_quality_id(&capa_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/capas/{capa_id}/review");
    forward_post(&state, &path, body).await
}

/// S439 — `POST /api/capas/:id/close`.
#[tauri::command]
pub async fn close_capa(state: State<'_, AppState>, capa_id: String) -> Result<Value, String> {
    validate_quality_id(&capa_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/capas/{capa_id}/close");
    forward_post(&state, &path, Value::Null).await
}

/// S439 — `GET /api/quality-alert` (dashboard banner counts).
#[tauri::command]
pub async fn quality_alert(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quality-alert", true).await
}

// ── S443 (ADR-0092) — QC inspection plans + inspections ──────────────

/// S443 — `GET /api/inspection-plans` (plan master-data list).
#[tauri::command]
pub async fn list_inspection_plans(
    state: State<'_, AppState>,
    product_id: Option<String>,
    include_archived: Option<bool>,
) -> Result<Value, String> {
    let mut params: Vec<String> = Vec::new();
    if let Some(p) = product_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params.push(format!("product_id={}", urlencode(p)));
    }
    if include_archived.unwrap_or(false) {
        params.push("include_archived=true".to_string());
    }
    let path = if params.is_empty() {
        "/api/inspection-plans".to_string()
    } else {
        format!("/api/inspection-plans?{}", params.join("&"))
    };
    forward_get(&state, &path, true).await
}

/// S443 — `POST /api/inspection-plans` (create plan).
#[tauri::command]
pub async fn create_inspection_plan(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/inspection-plans", body).await
}

/// S443 — `PUT /api/inspection-plans/:id` (edit plan).
#[tauri::command]
pub async fn update_inspection_plan(
    state: State<'_, AppState>,
    plan_id: String,
    body: Value,
) -> Result<Value, String> {
    forward_put(&state, &format!("/api/inspection-plans/{plan_id}"), body).await
}

/// S443 — `POST /api/inspection-plans/:id/archive` (archive-not-delete).
#[tauri::command]
pub async fn archive_inspection_plan(
    state: State<'_, AppState>,
    plan_id: String,
) -> Result<Value, String> {
    forward_post(
        &state,
        &format!("/api/inspection-plans/{plan_id}/archive"),
        Value::Object(Default::default()),
    )
    .await
}

/// S443 — `POST /api/qc-inspections` (record an inspection; verdict computed
/// server-side, auto-NCR on out-of-tolerance).
#[tauri::command]
pub async fn record_qc_inspection(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/qc-inspections", body).await
}

/// S443 — `GET /api/qc-inspections?wo_id=&part_uid=` (per-WO or per-part list).
#[tauri::command]
pub async fn list_qc_inspections(
    state: State<'_, AppState>,
    wo_id: Option<String>,
    part_uid: Option<String>,
) -> Result<Value, String> {
    let mut params: Vec<String> = Vec::new();
    if let Some(w) = wo_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("wo_id={}", urlencode(w)));
    }
    if let Some(p) = part_uid.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("part_uid={}", urlencode(p)));
    }
    let path = format!("/api/qc-inspections?{}", params.join("&"));
    forward_get(&state, &path, true).await
}

// ── ADR-0199 — QC/AS9102 FAIR + Certificate-of-Conformance reports ──────
//
// The 7 report routes are Defense-only (registered behind
// `qc_reporting_allowed()`); on a Portable build they are absent → the
// forward returns a 404 the SPA renders as "unavailable in this edition".
// The report LIFECYCLE is draft → issue (freezes the bytes + pins a
// SHA-256) → optionally void/supersede (a voided report no longer renders).
// Disposition is computed server-side, never sent from the UI.

/// ADR-0199 — `GET /api/qc-reports?wo_id=<id>` — reports drafted against a
/// work order, newest first. `wo_id` is required by the route.
#[tauri::command]
pub async fn list_qc_reports(state: State<'_, AppState>, wo_id: String) -> Result<Value, String> {
    let path = format!("/api/qc-reports?wo_id={}", urlencode(wo_id.trim()));
    forward_get(&state, &path, true).await
}

/// ADR-0199 — `POST /api/qc-reports` — draft a report against a work order.
/// Body `{ wo_id, report_kind?, template?, notes? }`. NOTE the wire/storage
/// asymmetry: to draft a Certificate of Conformance the body carries
/// `report_kind: "coc"` (the storage token), while the report reads back with
/// `report_kind: "certificate_of_conformance"` (the serde form). The SPA
/// composer owns that mapping. Returns `ReportWithLines` (201).
#[tauri::command]
pub async fn draft_qc_report(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/qc-reports", body).await
}

/// ADR-0199 — `GET /api/qc-reports/:id` — one report plus its frozen lines
/// (`ReportWithLines`).
#[tauri::command]
pub async fn get_qc_report(state: State<'_, AppState>, qcr_id: String) -> Result<Value, String> {
    forward_get(&state, &format!("/api/qc-reports/{qcr_id}"), true).await
}

/// ADR-0199 — `POST /api/qc-reports/:id/issue` — freeze + pin the SHA-256.
/// No body; only a drafted report can be issued (else 400). Returns the
/// now-issued `ReportWithLines`.
#[tauri::command]
pub async fn issue_qc_report(state: State<'_, AppState>, qcr_id: String) -> Result<Value, String> {
    forward_post(
        &state,
        &format!("/api/qc-reports/{qcr_id}/issue"),
        Value::Object(Default::default()),
    )
    .await
}

/// ADR-0199 — `POST /api/qc-reports/:id/void` — void or supersede a report.
/// Body `{ reason, superseded_by_qcr_id? }`; `reason` is required. Presence of
/// `superseded_by_qcr_id` makes the state `superseded` rather than `voided`.
#[tauri::command]
pub async fn void_qc_report(
    state: State<'_, AppState>,
    qcr_id: String,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, &format!("/api/qc-reports/{qcr_id}/void"), body).await
}

/// ADR-0199 — `GET /api/dispatches/:id/qc-reports` — reports bound to a
/// dispatch, in box order. (Binding happens at ship time, so this only
/// populates for shipped dispatches.)
#[tauri::command]
pub async fn list_dispatch_qc_reports(
    state: State<'_, AppState>,
    dsp_id: String,
) -> Result<Value, String> {
    forward_get(
        &state,
        &format!("/api/dispatches/{dsp_id}/qc-reports"),
        true,
    )
    .await
}

/// ADR-0199 — `POST /api/partners/:id/qc-report-template` — set (or clear,
/// with `template: null`) a partner's report-template override. POST-only;
/// there is no read route (the current value is not surfaced back).
#[tauri::command]
pub async fn set_partner_qc_report_template(
    state: State<'_, AppState>,
    partner_id: String,
    body: Value,
) -> Result<Value, String> {
    forward_post(
        &state,
        &format!("/api/partners/{partner_id}/qc-report-template"),
        body,
    )
    .await
}

/// ADR-0199 — `GET /api/qc-reports/:id/pdf` — render the report on demand.
/// Binary (`application/pdf`), so it rides `forward_get_bytes`; the SPA
/// re-wraps the `Vec<u8>` in a Blob for the browser download (same posture as
/// `download_invoice_pdf`). A voided/superseded report → 409 (no document).
#[tauri::command]
pub async fn download_qc_report_pdf(
    state: State<'_, AppState>,
    qcr_id: String,
) -> Result<Vec<u8>, String> {
    forward_get_bytes(&state, &format!("/api/qc-reports/{qcr_id}/pdf")).await
}

/// S443 — `GET /api/qc-stale-calibration` (dashboard stale-probe feed).
#[tauri::command]
pub async fn qc_stale_calibration(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/qc-stale-calibration", true).await
}

/// S443 — `POST /api/tenants/:slug/qc-calibration-window` (set the per-tenant
/// calibration-stale window in seconds). Body `{ "seconds": u64 }`.
#[tauri::command]
pub async fn set_qc_calibration_window(
    state: State<'_, AppState>,
    slug: String,
    body: Value,
) -> Result<Value, String> {
    forward_post(
        &state,
        &format!("/api/tenants/{slug}/qc-calibration-window"),
        body,
    )
    .await
}

/// S440 — `GET /api/purchase-orders` (PO list). Optional filter facets are
/// URL-encoded; an absent/blank facet is omitted. The backend scans in Rust.
#[tauri::command]
pub async fn list_purchase_orders(
    state: State<'_, AppState>,
    state_filter: Option<String>,
    vendor_partner_id: Option<String>,
    from: Option<String>,
    to: Option<String>,
) -> Result<Value, String> {
    let mut params: Vec<String> = Vec::new();
    let mut push = |k: &str, v: &Option<String>| {
        if let Some(s) = v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            params.push(format!("{k}={}", urlencode(s)));
        }
    };
    push("state", &state_filter);
    push("vendor_partner_id", &vendor_partner_id);
    push("from", &from);
    push("to", &to);
    let path = if params.is_empty() {
        "/api/purchase-orders".to_string()
    } else {
        format!("/api/purchase-orders?{}", params.join("&"))
    };
    forward_get(&state, &path, true).await
}

/// S440 — `POST /api/purchase-orders` (create PO). Body carries vendor +
/// currency + vat + lines. A blocked AVL vendor surfaces as a 409.
#[tauri::command]
pub async fn create_purchase_order(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/purchase-orders", body).await
}

/// S440 — `GET /api/purchase-orders/:id` (detail: lines + receipt history).
#[tauri::command]
pub async fn get_purchase_order(
    state: State<'_, AppState>,
    po_id: String,
) -> Result<Value, String> {
    validate_quality_id(&po_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/purchase-orders/{po_id}");
    forward_get(&state, &path, true).await
}

/// S440 — `POST /api/purchase-orders/:id/transition`. Body:
/// `{ to_state, approved_by_operator? }` (the approver is required when issuing).
#[tauri::command]
pub async fn transition_purchase_order(
    state: State<'_, AppState>,
    po_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_quality_id(&po_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/purchase-orders/{po_id}/transition");
    forward_post(&state, &path, body).await
}

/// S440 — `POST /api/purchase-orders/:id/receive`. Body:
/// `{ delivery_note_number, lines: [{ pol_id, received_quantity, inspection_pass,
/// inspection_notes?, heat_lot? }] }`.
#[tauri::command]
pub async fn receive_purchase_order(
    state: State<'_, AppState>,
    po_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_quality_id(&po_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/purchase-orders/{po_id}/receive");
    forward_post(&state, &path, body).await
}

/// S232 — `GET /api/products/:id/bom`. Read the active BOM lines for
/// a product. The Product detail page's BOM tab reads here.
#[tauri::command]
pub async fn get_product_bom(
    state: State<'_, AppState>,
    product_id: String,
) -> Result<Value, String> {
    validate_product_id(&product_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/products/{product_id}/bom");
    forward_get(&state, &path, true).await
}

/// S232 — `POST /api/products/:id/bom`. Replace the active BOM lines
/// (soft-retires the prior set per ADR-0062 §6). Body shape:
/// `{ lines: [{ component_id, qty_per_unit }, ...] }`.
#[tauri::command]
pub async fn put_product_bom(
    state: State<'_, AppState>,
    product_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_product_id(&product_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/products/{product_id}/bom");
    forward_post(&state, &path, body).await
}

// ── S233 / PR-229 — Per-routing-op Complete cascade + QA queue ──────

/// S233 — `POST /api/work-orders/:wo_id/routing-ops/:op_id/transitions`.
/// The Active op's Complete button POSTs `{ action: "complete",
/// idempotency_key }`. Response carries the updated op + the auto-
/// activated next op (if any) + the auto-created QA inspection id.
#[tauri::command]
pub async fn transition_routing_op(
    state: State<'_, AppState>,
    wo_id: String,
    op_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_wo_id(&wo_id).map_err(|e| format!("{e:#}"))?;
    validate_qa_or_routing_op_id(&op_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/work-orders/{wo_id}/routing-ops/{op_id}/transitions");
    forward_post(&state, &path, body).await
}

/// S233 — `GET /api/qa-inspections[?state=&limit=&offset=]`. The QA
/// queue tab reads here. `state` is a closed-vocab `QaState` storage
/// string (pending/passed/failed/reworking/disposed).
#[tauri::command]
pub async fn list_qa_inspections(
    state: State<'_, AppState>,
    state_filter: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Value, String> {
    let mut path = String::from("/api/qa-inspections?");
    if let Some(s) = state_filter {
        path.push_str(&format!("state={s}&"));
    }
    if let Some(n) = limit {
        path.push_str(&format!("limit={n}&"));
    }
    if let Some(n) = offset {
        path.push_str(&format!("offset={n}"));
    }
    forward_get(&state, &path, true).await
}

/// S233 — `GET /api/qa-inspections/:id`.
#[tauri::command]
pub async fn get_qa_inspection(state: State<'_, AppState>, qa_id: String) -> Result<Value, String> {
    validate_qa_or_routing_op_id(&qa_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/qa-inspections/{qa_id}");
    forward_get(&state, &path, true).await
}

/// S233 — `POST /api/qa-inspections/:id/decisions`. Body shape:
/// `{ decision: "pass" | "fail" | "rework" | "dispose", reason?,
/// measurement?, idempotency_key }`. The SPA NEVER supplies
/// `source_event_id` — adapter event handlers only (ADR-0063 §3).
#[tauri::command]
pub async fn decide_qa_inspection(
    state: State<'_, AppState>,
    qa_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_qa_or_routing_op_id(&qa_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/qa-inspections/{qa_id}/decisions");
    forward_post(&state, &path, body).await
}

// ── S234 / PR-230 / ADR-0064 — Stage 3 Phase γ Dispatch board v1 ────

/// S234 — `GET /api/dispatches[?state=&limit=&offset=]`. The Dispatch
/// board tab reads here. `state` is closed-vocab `DispatchState`
/// storage string (drafted/shipped/cancelled).
#[tauri::command]
pub async fn list_dispatches(
    state: State<'_, AppState>,
    state_filter: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Value, String> {
    let mut path = String::from("/api/dispatches?");
    if let Some(s) = state_filter {
        path.push_str(&format!("state={s}&"));
    }
    if let Some(n) = limit {
        path.push_str(&format!("limit={n}&"));
    }
    if let Some(n) = offset {
        path.push_str(&format!("offset={n}"));
    }
    forward_get(&state, &path, true).await
}

/// S234 — `GET /api/dispatches/:id`.
#[tauri::command]
pub async fn get_dispatch(state: State<'_, AppState>, dsp_id: String) -> Result<Value, String> {
    validate_qa_or_routing_op_id(&dsp_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/dispatches/{dsp_id}");
    forward_get(&state, &path, true).await
}

/// S234 — `GET /api/dispatches/eligible-work-orders[?limit=]`. The
/// SPA's "Ready to dispatch" panel reads here.
#[tauri::command]
pub async fn list_eligible_work_orders(
    state: State<'_, AppState>,
    limit: Option<u32>,
) -> Result<Value, String> {
    let mut path = String::from("/api/dispatches/eligible-work-orders?");
    if let Some(n) = limit {
        path.push_str(&format!("limit={n}"));
    }
    forward_get(&state, &path, true).await
}

/// S234 — `POST /api/dispatches`. Body shape: `{ wo_id, partner_id,
/// notes?, idempotency_key }`. Refuses ineligible WO + duplicate-for-WO
/// loud per ADR-0064 §2.
#[tauri::command]
pub async fn create_dispatch(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/dispatches", body).await
}

/// S234 — `POST /api/dispatches/:id/ship`. Body shape: `{ carrier_kind,
/// tracking_number?, shipped_at?, idempotency_key }`. Atomic per
/// ADR-0064 §4 + §5 + invariant #1.
#[tauri::command]
pub async fn mark_dispatch_shipped(
    state: State<'_, AppState>,
    dsp_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_qa_or_routing_op_id(&dsp_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/dispatches/{dsp_id}/ship");
    forward_post(&state, &path, body).await
}

/// S234 — `POST /api/dispatches/:id/cancel`. Body is empty (the cancel
/// action carries no operator-typed data per ADR-0064 §7).
#[tauri::command]
pub async fn cancel_dispatch(state: State<'_, AppState>, dsp_id: String) -> Result<Value, String> {
    validate_qa_or_routing_op_id(&dsp_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/dispatches/{dsp_id}/cancel");
    forward_post(&state, &path, serde_json::json!({})).await
}

/// S236 / PR-230b — `GET /api/invoice-drafts`. The SPA's unified
/// invoice list reads here on init (alongside `list_invoices`); the
/// route exposes the new third row source.
#[tauri::command]
pub async fn list_invoice_drafts(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/invoice-drafts", true).await
}

/// S236 / PR-230b — `GET /api/invoice-drafts/:id`. Used by the SPA's
/// draft prefill flow + dispatch-detail click-through.
#[tauri::command]
pub async fn get_invoice_draft(
    state: State<'_, AppState>,
    drf_id: String,
) -> Result<Value, String> {
    validate_qa_or_routing_op_id(&drf_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/invoice-drafts/{drf_id}");
    forward_get(&state, &path, true).await
}

/// ADR-0123 §D1 — `POST /api/invoice-drafts/<drf_id>/promote`.
///
/// Issues an invoice AND binds it to the shipment the named draft came from,
/// in one backend transaction. The body is the ordinary issue body: the draft
/// carries partner / product / qty but NO price, currency, dates or bank, so
/// the operator still supplies the commercial terms. What the operator does
/// NOT supply is the provenance — the server reads that off the draft row.
#[tauri::command]
pub async fn promote_invoice_draft(
    state: State<'_, AppState>,
    drf_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_qa_or_routing_op_id(&drf_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/invoice-drafts/{drf_id}/promote");
    forward_post(&state, &path, body).await
}

/// S236 / PR-230b — `DELETE /api/invoice-drafts/:id`. No-op idempotent
/// on absent rows (the backend returns 404 silently mapped to
/// `Ok(())`); the inline quick-action on Draft list rows calls here.
///
/// ADR-0123 §D5 — the backend REFUSES a promoted draft: that row is what an
/// auditor checks the invoice's shipment provenance against.
#[tauri::command]
pub async fn delete_invoice_draft(
    state: State<'_, AppState>,
    drf_id: String,
) -> Result<(), String> {
    validate_qa_or_routing_op_id(&drf_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/invoice-drafts/{drf_id}");
    forward_delete(&state, &path).await
}

/// PR-72 / session-94 — `GET /api/seller/banks`. Used by the SPA's
/// Tenant Settings page (bank-accounts subsection) + the
/// SellerConfigWizard's multi-row block to render the current
/// per-tenant bank-account collection. Body is `{banks: [...]}`.
#[tauri::command]
pub async fn list_seller_banks(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/seller/banks", true).await
}

/// PR-72 / session-94 — `POST /api/seller/banks`. The Tenant Settings
/// "Add bank account" modal + the SetupWizard's "+ Add another bank
/// account" affordance POST here. Body shape mirrors the backend
/// `SellerBankInputs` (snake_case `currency`, `account_number`,
/// `bank_name`, `swift_bic`, `set_as_default`).
#[tauri::command]
pub async fn create_seller_bank(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_post(&state, "/api/seller/banks", body).await
}

/// PR-72 / session-94 — `PUT /api/seller/banks/:id`. The "Edit"
/// affordance on the bank-accounts list PUTs here.
#[tauri::command]
pub async fn update_seller_bank(
    state: State<'_, AppState>,
    bank_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_bank_id(&bank_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/seller/banks/{bank_id}");
    forward_put(&state, &path, body).await
}

/// PR-72 / session-94 — `POST /api/seller/banks/:id/set-default`.
/// The "Set as default" per-row button POSTs here (no body).
#[tauri::command]
pub async fn set_default_seller_bank(
    state: State<'_, AppState>,
    bank_id: String,
) -> Result<Value, String> {
    validate_bank_id(&bank_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/seller/banks/{bank_id}/set-default");
    forward_post(&state, &path, Value::Null).await
}

/// PR-72 / session-94 — `DELETE /api/seller/banks/:id`. The "Delete"
/// per-row button POSTs here. 409 Conflict surfaces if the delete
/// would leave a currency unrepresented while others still have
/// entries (the brief's explicit refusal rule).
#[tauri::command]
pub async fn delete_seller_bank(
    state: State<'_, AppState>,
    bank_id: String,
) -> Result<Value, String> {
    validate_bank_id(&bank_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/seller/banks/{bank_id}");
    forward_delete_returning_json(&state, &path).await
}

/// PR-89 — `GET /api/seller/numbering`. The Tenant Settings "Invoice
/// numbering" subsection calls this on open to render the persisted
/// template (or the default INV-default/NNNNN shape when absent).
#[tauri::command]
pub async fn get_seller_numbering(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/seller/numbering", true).await
}

/// PR-89 — `PUT /api/seller/numbering`. The "Save" button on the
/// Invoice numbering builder PUTs the assembled template body here.
/// Backend validates (closed-vocab on segment kinds + reset policy,
/// NAV-charset on Literal segments, exactly-one-counter, etc.) and
/// atomically replaces the `[seller.numbering]` section of
/// seller.toml — preserving identity + bank sections.
#[tauri::command]
pub async fn put_seller_numbering(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_put(&state, "/api/seller/numbering", body).await
}

// ── PR-92 / ADR-0047 — SMTP commands ─────────────────────────────

/// PR-92 — `GET /api/smtp-config`. The Tenant Settings SMTP
/// subsection calls this on open. Returns the `[seller.smtp]` config
/// (non-secrets only) + a `passwordSet` flag probing the keychain;
/// NEVER carries the password itself.
#[tauri::command]
pub async fn get_smtp_config(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/smtp-config", true).await
}

/// PR-92 — `PUT /api/smtp-config`. The SMTP-settings save button
/// PUTs the operator-typed config here. The body may include an
/// optional `password` field — if present, the backend writes it to
/// the OS keychain (the password NEVER lands on disk / in
/// seller.toml). Non-secret fields are merged into
/// `[seller.smtp]` without clobbering other sections.
#[tauri::command]
pub async fn put_smtp_config(state: State<'_, AppState>, body: Value) -> Result<Value, String> {
    forward_put(&state, "/api/smtp-config", body).await
}

/// PR-98 — `POST /api/seller/smtp/test`. The TenantSettings "Test
/// connection" button calls this with the operator-typed form values.
/// Backend opens a TLS handshake + AUTH + NOOP without sending mail
/// or persisting anything. Returns a typed `SmtpTestOutcome`.
#[tauri::command]
pub async fn test_smtp_connection(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/seller/smtp/test", body).await
}

/// PR-92 — `POST /api/invoices/:id/email`. The "Email to buyer"
/// manual-send button on InvoiceDetail calls this. The backend
/// resolves the buyer's email from the partners table, renders the
/// PDF + optionally attaches the NAV XML, sends over TLS, and writes
/// the `InvoiceEmailedSent` audit-ledger entry (success OR failure).
#[tauri::command]
pub async fn email_invoice_to_buyer(
    state: State<'_, AppState>,
    invoice_id: String,
) -> Result<Value, String> {
    forward_post(
        &state,
        &format!("/api/invoices/{invoice_id}/email"),
        serde_json::json!({}),
    )
    .await
}

// ── PR-179 / session-179 — AP module SPA surface ─────────────────────
//
// Five `#[tauri::command]` wrappers around the S177/S178 backend
// routes. The SPA's `IncomingInvoiceList` route consumes these to
// fetch + manage the AP-side mirror. Wire shapes are documented on
// the backend handlers in `apps/aberp/src/serve.rs` (`handle_list_
// incoming_invoices`, `handle_mark_incoming_paid`, etc.) — these
// commands are pure pass-throughs.

/// `GET /api/incoming-invoices` — returns the AP-side mirror rows.
/// All filters are server-side closed-vocab; this command does not
/// surface them today (the SPA filters client-side over the
/// in-memory list per the AR-side posture).
#[tauri::command]
pub async fn list_incoming_invoices(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/incoming-invoices", true).await
}

/// `POST /api/incoming-invoices/:id/mark-paid` — closed-vocab
/// transition (`Outstanding` → `Paid`). No body.
#[tauri::command]
pub async fn mark_incoming_paid(
    state: State<'_, AppState>,
    incoming_id: String,
) -> Result<Value, String> {
    validate_invoice_id(&incoming_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/incoming-invoices/{incoming_id}/mark-paid");
    forward_post(&state, &path, Value::Null).await
}

/// `POST /api/incoming-invoices/:id/mark-outstanding` — closed-vocab
/// transition (`Paid` or `Irrelevant` → `Outstanding`). The two-step
/// rule (no direct `Paid ↔ Irrelevant`) is enforced backend-side;
/// the SPA must surface the 400 error verbatim when it hits.
#[tauri::command]
pub async fn mark_incoming_outstanding(
    state: State<'_, AppState>,
    incoming_id: String,
) -> Result<Value, String> {
    validate_invoice_id(&incoming_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/incoming-invoices/{incoming_id}/mark-outstanding");
    forward_post(&state, &path, Value::Null).await
}

/// `POST /api/incoming-invoices/:id/mark-irrelevant` — closed-vocab
/// transition (`Outstanding` → `Irrelevant`). Body is
/// `{ "reason": "<non-empty>" }`; backend loud-fails an empty reason
/// with HTTP 400 (`ReasonRequiredForIrrelevant`).
#[tauri::command]
pub async fn mark_incoming_irrelevant(
    state: State<'_, AppState>,
    incoming_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_invoice_id(&incoming_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/incoming-invoices/{incoming_id}/mark-irrelevant");
    forward_post(&state, &path, body).await
}

/// `POST /api/incoming-invoices/sync-now` — operator-clicked manual
/// trigger for the AP digest sweep. Synchronous (blocks the response
/// until the cycle returns counts), same code path as the cadence
/// daemon. Returns the typed summary the SPA renders in the toast.
#[tauri::command]
pub async fn sync_incoming_invoices_now(state: State<'_, AppState>) -> Result<Value, String> {
    forward_post(&state, "/api/incoming-invoices/sync-now", Value::Null).await
}

/// S197 / PR-197 — `GET /api/incoming-invoices/:id/xml`. Returns the
/// raw NAV InvoiceData XML bytes for an AP-side row whose S197
/// `queryInvoiceData` follow-on fetch has populated `nav_xml_path`.
/// Body is `application/xml`, not JSON — relays through
/// [`forward_get_bytes`] (the same binary-body seam the PDF download
/// uses). The SPA wraps the `Vec<u8>` in a `Blob` for the
/// browser-native save dialog.
#[tauri::command]
pub async fn download_incoming_xml(
    state: State<'_, AppState>,
    incoming_id: String,
) -> Result<Vec<u8>, String> {
    validate_invoice_id(&incoming_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/incoming-invoices/{incoming_id}/xml");
    forward_get_bytes(&state, &path).await
}

// ── S211 / PR-210 — quote-intake SPA surface ─────────────────────────
//
// Four pass-through commands for the new Quote Intake section in
// Tenant Settings + the operational Quotes tab. The backend stores
// the bearer token in the OS keychain (never round-trips it via the
// SPA); non-secrets live in seller.toml [quote_intake]. See the
// backend handlers in `apps/aberp/src/serve.rs` for wire shapes.

/// `GET /api/quote-intake/config` — returns the persisted config,
/// `has_token` keychain probe, `env_override_active` flag (the env-var
/// path overrides the toml/keychain path at boot — when active the SPA
/// shows the values for read-only inspection only), and the latest
/// `QuoteIntakePollCompleted` audit summary for the status panel.
#[tauri::command]
pub async fn get_quote_intake_config(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quote-intake/config", true).await
}

/// `PUT /api/quote-intake/config` — writes `[quote_intake]` to
/// seller.toml (merge-not-replace) and OPTIONALLY rotates the bearer
/// token in the keychain (when `token` is present and non-empty).
/// The daemon does NOT hot-reload — restart required to apply changes.
#[tauri::command]
pub async fn put_quote_intake_config(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_put(&state, "/api/quote-intake/config", body).await
}

/// `POST /api/quote-intake/test` — read-only probe of the sister
/// service. Issues a `GET /api/quotes?status=approved` with the
/// configured URL + (typed token OR existing keychain entry); reports
/// the typed outcome WITHOUT persisting anything (no token write,
/// no remote state mutation).
#[tauri::command]
pub async fn test_quote_intake_connection(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/quote-intake/test", body).await
}

/// `GET /api/quote-intake/quotes` — returns the staged `quote_intake_log`
/// rows for the operator's Quotes tab. Per-row fields extracted lossy
/// from the daemon-side raw payload (contact name/email/company,
/// material, quantity, notes) plus the durable id + timestamps.
#[tauri::command]
pub async fn list_quote_intake(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quote-intake/quotes", true).await
}

/// S255 / PR-244 — operator-clicked pickup. `POST /api/quotes/{quote_id}/pickup-as-draft`
/// mints an `invoice_draft` referencing the quote + emits the
/// `InvoicePickedUpFromQuote` audit row. Returns the `PickupQuoteOutcome`
/// shape ({drf_id, partner_id, partner_created, was_existing}) the SPA's
/// QuotesList uses to navigate to the new draft and surface the
/// new-partner notice.
#[tauri::command]
pub async fn pickup_quote_as_draft(
    state: State<'_, AppState>,
    quote_id: String,
) -> Result<Value, String> {
    let path = format!("/api/quotes/{quote_id}/pickup-as-draft");
    forward_post(&state, &path, Value::Null).await
}

/// S256 / PR-245 — one polled endpoint feeding the sidebar badge +
/// arrival toast + 401 prompt. `GET /api/quote-intake/notifications`
/// returns `{ unpicked_count, errored_count, live_ready, live_arrivals,
/// auth_paused }`. Polled by App.svelte on a timer.
#[tauri::command]
pub async fn quote_intake_notifications(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quote-intake/notifications", true).await
}

/// S256 / PR-245 — dead-letter recovery: re-parse the stored payload of
/// an `error`-state quote. `POST /api/quote-intake/{quote_id}/retry-parse`.
/// 200 on success (row flips to `staged`); 422 if still malformed.
#[tauri::command]
pub async fn quote_intake_retry_parse(
    state: State<'_, AppState>,
    quote_id: String,
) -> Result<Value, String> {
    let path = format!("/api/quote-intake/{quote_id}/retry-parse");
    forward_post(&state, &path, Value::Null).await
}

/// S256 / PR-245 — dismiss a quote (typically a dead-letter error row).
/// `POST /api/quote-intake/{quote_id}/mark-irrelevant`.
#[tauri::command]
pub async fn quote_intake_mark_irrelevant(
    state: State<'_, AppState>,
    quote_id: String,
) -> Result<Value, String> {
    let path = format!("/api/quote-intake/{quote_id}/mark-irrelevant");
    forward_post(&state, &path, Value::Null).await
}

/// S279 / PR-265 — read-only list of the pricing-pipeline jobs table
/// (Fetched/Extracting/Pricing/Rendering/PostingBack/Posted/Failed).
/// The daemon is the only writer; the SPA shows progress + the retry
/// affordance on Failed rows.
#[tauri::command]
pub async fn list_quote_pricing_jobs(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quote-pricing-jobs", true).await
}

/// S349 / PR-40 (U1) — full single-row detail for the operator panel.
/// `GET /api/quote-pricing-jobs/{quote_id}`. Carries the pricing
/// breakdown, FeatureGraph, CAD filename, PDF presence + the list-row
/// fields. 404 surfaces as an `Err(String)` the SPA renders inline.
#[tauri::command]
pub async fn get_quote_pricing_job(
    state: State<'_, AppState>,
    quote_id: String,
) -> Result<Value, String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}");
    forward_get(&state, &path, true).await
}

/// S349 / PR-40 (U1) — paginated per-row audit trail feeding the detail
/// panel's status timeline + last-writeback-outcome + raw-events
/// sections. `GET /api/quote-pricing-jobs/{quote_id}/audit?limit&offset`.
#[tauri::command]
pub async fn get_quote_pricing_job_audit(
    state: State<'_, AppState>,
    quote_id: String,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Value, String> {
    let mut path = format!("/api/quote-pricing-jobs/{quote_id}/audit");
    let mut params: Vec<String> = Vec::new();
    if let Some(l) = limit {
        params.push(format!("limit={l}"));
    }
    if let Some(o) = offset {
        params.push(format!("offset={o}"));
    }
    if !params.is_empty() {
        path.push('?');
        path.push_str(&params.join("&"));
    }
    forward_get(&state, &path, true).await
}

/// S352 / PR-41 — stream the rendered quote PDF bytes for the operator
/// panel's View/Download buttons. `GET /api/quote-pricing-jobs/{quote_id}
/// /pdf`. Binary (`application/pdf`), so it rides `forward_get_bytes`
/// (Bearer-authenticated) and crosses to the SPA as a `Vec<u8>` the SPA
/// re-wraps in a `Blob`. A 404 (`PdfNotRendered` / `PdfFileMissing` /
/// missing row) surfaces as an `Err(String)` carrying the backend body
/// so the panel can render it inline.
#[tauri::command]
pub async fn download_quote_pricing_job_pdf(
    state: State<'_, AppState>,
    quote_id: String,
) -> Result<Vec<u8>, String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}/pdf");
    forward_get_bytes(&state, &path).await
}

/// S279 / PR-265 — re-enqueue a Failed job at Fetched. Bumps the row's
/// attempt counter so the next QuotePricingFailed audit row's
/// idempotency key doesn't UNIQUE-collide with the prior failure.
#[tauri::command]
pub async fn retry_quote_pricing_job(
    state: State<'_, AppState>,
    quote_id: String,
) -> Result<Value, String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}/retry");
    forward_post(&state, &path, Value::Null).await
}

/// S391/F — delete a permanently-Failed pricing job.
/// `DELETE /api/quote-pricing-jobs/{quote_id}`. The backend refuses (409)
/// any row not in `Failed` state; the SPA only offers Delete on Failed
/// rows and confirms before sending.
#[tauri::command]
pub async fn delete_quote_pricing_job(
    state: State<'_, AppState>,
    quote_id: String,
) -> Result<(), String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}");
    forward_delete(&state, &path).await
}

/// S350 / PR-39 (U5) — operator material-grade override.
/// `PATCH /api/quote-pricing-jobs/{quote_id}` with body
/// `{ material_grade }`. The backend validates the grade against the
/// catalogue (400 `MaterialNotInCatalogue`), refuses a terminal/in-flight
/// row (409 `JobNotEditable`), else rewrites the grade, resets the row to
/// Fetched (re-enters pricing), bumps `attempt_n`, and emits the
/// `quote.material_grade_edited` audit row. The SPA branches on the
/// wrapped error string to render the right inline message.
#[tauri::command]
pub async fn edit_quote_pricing_job_material(
    state: State<'_, AppState>,
    quote_id: String,
    material_grade: String,
) -> Result<Value, String> {
    let path = format!("/api/quote-pricing-jobs/{quote_id}");
    forward_patch(
        &state,
        &path,
        serde_json::json!({ "material_grade": material_grade }),
    )
    .await
}

/// S282 / PR-267 — read the pricing-pipeline daemon status (Python-venv
/// resolution outcome + poll cadence + spawned flag). Drives the SPA's
/// `PricingJobsList` empty-state copy: GREEN active vs RED venv-missing
/// vs AMBER resolved-but-spawn-errored.
#[tauri::command]
pub async fn quote_pipeline_status(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quote-pipeline/status", true).await
}

/// S307 / PR-276 — read the email-outbox poll daemon status (ADR-0009).
/// Drives the SPA panel above the email-relay queue inspector: last
/// poll, last seen cursor, in-flight count, lifetime counters, panic
/// count.
#[tauri::command]
pub async fn email_outbox_status(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/quote-pipeline/email-outbox/status", true).await
}

/// S272 / PR-261 — DEAL saga (ADR-0067). `POST /api/quote-intake/{quote_id}/deal`
/// with body `{ deal_token, refresh_ack? }`. Backend mints SO/WO
/// placeholder ids + emits three audit entries in a single tx; 409s
/// carry a machine code (`stock_alert_refresh_required` /
/// `deal_token_mismatch` / `deal_already_issued` / `not_actionable`)
/// the SPA toast routes on. The SPA gates the click on the typed
/// REFRESH token + the BIG/RED single-use DEAL token; this command is
/// the server-side gate (defense-in-depth per
/// [[trust-code-not-operator]]).
#[tauri::command]
pub async fn quote_intake_deal(
    state: State<'_, AppState>,
    quote_id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quote-intake/{quote_id}/deal");
    forward_post(&state, &path, body).await
}

/// S403 — operator REFUSE-with-reason. `POST
/// /api/quote-intake/:quote_id/refuse { reason }`. Flips the intake row
/// to `refused`, audits, queues the bilingual customer e-mail, and
/// best-effort writes back the storefront `rejected` status. 400 on a
/// missing / short reason (`invalid_reason`); 404 `not_staged`; 409
/// `not_actionable` / `deal_already_issued`. The SPA modal validates the
/// reason too, but this command is the server-side gate per
/// [[trust-code-not-operator]].
#[tauri::command]
pub async fn quote_intake_refuse(
    state: State<'_, AppState>,
    quote_id: String,
    body: Value,
) -> Result<Value, String> {
    let path = format!("/api/quote-intake/{quote_id}/refuse");
    forward_post(&state, &path, body).await
}

/// S180 / PR-180 — operator-clicked NAV-as-DR restore wizard.
/// `POST /api/restore-from-nav-outgoing { year }`. Synchronous (walks
/// 12 months × pagination against NAV); the SPA gates the click on
/// the "type RESTORE" confirmation. Returns `RestoreSummary` for the
/// result panel.
#[tauri::command]
pub async fn restore_from_nav_outgoing(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/restore-from-nav-outgoing", body).await
}

/// S261 / PR-250 — read-only Preview (dry-run) step. `POST
/// /api/restore-from-nav-preview { year }`. Walks NAV, computes
/// would-import counts + gap warnings + checksum, writes NOTHING.
/// Returns `RestorePreview` for the wizard's Preview step.
#[tauri::command]
pub async fn restore_from_nav_preview(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/restore-from-nav-preview", body).await
}

/// S261 / PR-250 — restore-in-progress lock status. `GET
/// /api/restore-lock`. Drives the "Restore in progress" banner + the
/// boot-crash-recovery surface. Returns `{ lock: RestoreLock | null }`.
#[tauri::command]
pub async fn restore_lock_status(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/restore-lock", true).await
}

/// S261 / PR-250 — abandon a held restore lock (crash-recovery escape
/// hatch). `POST /api/restore-lock/abandon { confirm_token }`. The SPA
/// gates the click on the typed RESTORE ceremony token.
#[tauri::command]
pub async fn restore_lock_abandon(
    state: State<'_, AppState>,
    body: Value,
) -> Result<Value, String> {
    forward_post(&state, "/api/restore-lock/abandon", body).await
}

/// S180 / PR-180 — list every restored invoice for the tenant. Used
/// by the wizard's "already-restored" panel + the upcoming
/// restored-invoice list view.
#[tauri::command]
pub async fn list_restored_invoices(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/restored-invoices", true).await
}

/// S235 / PR-231 — Workshop / Műhely operator dashboard. Forwards to
/// the backend's `GET /api/workshop/dashboard` aggregator. No params:
/// the backend always returns the full bundle (WO + low-stock + QA +
/// dispatch + today + recent activity + adapter snapshot).
#[tauri::command]
pub async fn get_workshop_dashboard(state: State<'_, AppState>) -> Result<Value, String> {
    forward_get(&state, "/api/workshop/dashboard", true).await
}

/// S225 / PR-221 — financial-statistics dashboard. Forwards to the
/// backend's `GET /api/reports/financial` aggregator. All query params
/// are optional; the backend defaults to current month + `teljesites`
/// date basis when empty. S262 / PR-251 adds `top_n` (top-customers /
/// top-vendors list size; backend defaults to 10, clamps to 1..=50).
#[tauri::command]
pub async fn get_financial_report(
    state: State<'_, AppState>,
    period: Option<String>,
    date_basis: Option<String>,
    top_n: Option<u32>,
) -> Result<Value, String> {
    let mut path = String::from("/api/reports/financial");
    let mut sep = '?';
    if let Some(p) = &period {
        if !p.is_empty() {
            path.push(sep);
            path.push_str("period=");
            path.push_str(&urlencode(p));
            sep = '&';
        }
    }
    if let Some(b) = &date_basis {
        if !b.is_empty() {
            path.push(sep);
            path.push_str("date_basis=");
            path.push_str(&urlencode(b));
            sep = '&';
        }
    }
    if let Some(n) = top_n {
        path.push(sep);
        path.push_str("top_n=");
        path.push_str(&n.to_string());
    }
    forward_get(&state, &path, true).await
}

/// S220 / PR-217 — operator-paced manual partner link on a restored
/// ExtNav row. Per [[aberp-extnav-partner-nav-gap]] NAV does not expose
/// buyer info for invoices submitted via other software; this command
/// is the operator's escape hatch for annotating those rows with the
/// partner from their own records.
///
/// Body shape: `{ partner_id: string | null }`. `null` clears any
/// previous link.
///
/// Returns the post-write denormalized snapshot
/// (`partner_id` + `customer_*`) so the SPA can refresh the row inline
/// without a second list-restored round trip.
#[tauri::command]
pub async fn set_restored_partner(
    state: State<'_, AppState>,
    restored_id: String,
    body: Value,
) -> Result<Value, String> {
    validate_invoice_id(&restored_id).map_err(|e| format!("{e:#}"))?;
    let path = format!("/api/restored-invoices/{restored_id}/partner");
    forward_post(&state, &path, body).await
}

/// PR-45a / session-61 — the SPA's Retry button calls this command
/// from the "backend boot failed" error pane. Spawns a fresh
/// `boot_backend` attempt; the SPA continues polling
/// `get_boot_status` and re-renders based on the lifecycle that
/// follows. On a successful retry the SPA flips from the error pane
/// to the normal screen with no further operator action.
///
/// Note the boot_state reset happens inside `boot_backend` itself
/// (idempotent), so the SPA sees `starting` immediately on the next
/// poll.
#[tauri::command]
pub async fn retry_boot(app: AppHandle) -> Result<(), String> {
    // Spawn on the Tauri-owned async runtime so the await on this
    // command returns immediately — the SPA does not want a Retry
    // click to block on the full boot timeline.
    tauri::async_runtime::spawn(async move {
        if let Err(e) = boot_backend(&app).await {
            let message = format!("{e:#}");
            tracing::error!(error = %message, "backend boot failed (retry)");
            let state = app.state::<AppState>();
            let mut guard = match state.boot_state.lock() {
                Ok(g) => g,
                Err(e) => {
                    tracing::error!(error = %e, "boot_state mutex poisoned on retry");
                    return;
                }
            };
            *guard = crate::BootState {
                status: BootStatus::Failed,
                error: Some(message),
            };
        }
    });
    Ok(())
}

/// Single point of contact with the backend. Locks the backend
/// mutex briefly to grab `url + token + client` and releases before
/// the HTTP roundtrip so command latency doesn't serialise across
/// the shell.
async fn forward_get(
    state: &State<'_, AppState>,
    path: &str,
    authenticated: bool,
) -> Result<Value, String> {
    let (url, token, client) = {
        let guard = state.backend.lock().await;
        let backend = guard
            .as_ref()
            .ok_or_else(|| "backend not ready yet — wait a moment and retry".to_string())?;
        (
            format!("{}{}", backend.url, path),
            backend.session_token.clone(),
            backend.client.clone(),
        )
    };

    let mut req = client.get(&url);
    if authenticated {
        req = req.bearer_auth(&token);
    }
    let resp = req
        .send()
        .await
        .with_context(|| format!("HTTPS GET {url}"))
        .map_err(|e| format!("{e:#}"))?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .with_context(|| format!("read body of {url}"))
        .map_err(|e| format!("{e:#}"))?;

    if !status.is_success() {
        return Err(format!("backend returned {status} for {path}: {body}"));
    }
    let value: Value = serde_json::from_str(&body)
        .with_context(|| format!("parse JSON body of {url}: `{body}`"))
        .map_err(|e| format!("{e:#}"))?;
    Ok(value)
}

/// PR-44ε.UI / session-58 — binary-body sibling of [`forward_get`].
///
/// The four pre-existing routes return JSON; the new
/// `/invoices/<id>/pdf` route returns `application/pdf` bytes. JSON
/// decoding is wrong for those bytes — a `serde_json::from_str` on a
/// PDF would always fail at the first non-JSON byte. This helper
/// reads the response as raw bytes and surfaces non-2xx as an error
/// string (matching the JSON path's posture).
async fn forward_get_bytes(state: &State<'_, AppState>, path: &str) -> Result<Vec<u8>, String> {
    let (url, token, client) = {
        let guard = state.backend.lock().await;
        let backend = guard
            .as_ref()
            .ok_or_else(|| "backend not ready yet — wait a moment and retry".to_string())?;
        (
            format!("{}{}", backend.url, path),
            backend.session_token.clone(),
            backend.client.clone(),
        )
    };

    let resp = client
        .get(&url)
        .bearer_auth(&token)
        .send()
        .await
        .with_context(|| format!("HTTPS GET {url}"))
        .map_err(|e| format!("{e:#}"))?;

    let status = resp.status();
    if !status.is_success() {
        // Try to surface the backend error JSON body if present so the
        // SPA renders the loud-fail message; falls back to "<no body>"
        // on a read failure rather than swallowing it silently.
        let body = resp
            .text()
            .await
            .unwrap_or_else(|_| "<no body>".to_string());
        return Err(format!("backend returned {status} for {path}: {body}"));
    }
    let bytes = resp
        .bytes()
        .await
        .with_context(|| format!("read bytes of {url}"))
        .map_err(|e| format!("{e:#}"))?;
    Ok(bytes.to_vec())
}

/// PR-44ζ / session-59 — POST sibling of [`forward_get`]. Sends
/// `body` as the request's JSON body; surfaces the backend's typed
/// 4xx error message verbatim to the SPA (so the inline-error pane
/// renders the actionable "customer name is required" rather than an
/// opaque "internal error"). The four pre-existing JSON routes are
/// all GETs; this is the first POST seam — kept narrow, no shared
/// helper with `forward_get` because the body + method differ at the
/// `RequestBuilder` layer.
async fn forward_post(
    state: &State<'_, AppState>,
    path: &str,
    body: Value,
) -> Result<Value, String> {
    let (url, token, client) = {
        let guard = state.backend.lock().await;
        let backend = guard
            .as_ref()
            .ok_or_else(|| "backend not ready yet — wait a moment and retry".to_string())?;
        (
            format!("{}{}", backend.url, path),
            backend.session_token.clone(),
            backend.client.clone(),
        )
    };

    let resp = client
        .post(&url)
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("HTTPS POST {url}"))
        .map_err(|e| format!("{e:#}"))?;

    let status = resp.status();
    let response_body = resp
        .text()
        .await
        .with_context(|| format!("read body of {url}"))
        .map_err(|e| format!("{e:#}"))?;

    if !status.is_success() {
        // Surface the backend's typed `{ "error": "..." }` body verbatim
        // so the SPA can render the operator-actionable message inline.
        // A non-JSON body (rare) falls through as the raw text.
        return Err(format!(
            "backend returned {status} for {path}: {response_body}"
        ));
    }
    let value: Value = serde_json::from_str(&response_body)
        .with_context(|| format!("parse JSON body of {url}: `{response_body}`"))
        .map_err(|e| format!("{e:#}"))?;
    Ok(value)
}

/// PR-54 / session-74 — PUT sibling of [`forward_post`]. Used by
/// `/api/partners/:id` updates. The body shape is identical to POST;
/// only the HTTP method differs (PUT for an existence-required update
/// vs POST for a create-or-validate).
async fn forward_put(
    state: &State<'_, AppState>,
    path: &str,
    body: Value,
) -> Result<Value, String> {
    let (url, token, client) = {
        let guard = state.backend.lock().await;
        let backend = guard
            .as_ref()
            .ok_or_else(|| "backend not ready yet — wait a moment and retry".to_string())?;
        (
            format!("{}{}", backend.url, path),
            backend.session_token.clone(),
            backend.client.clone(),
        )
    };

    let resp = client
        .put(&url)
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("HTTPS PUT {url}"))
        .map_err(|e| format!("{e:#}"))?;

    let status = resp.status();
    let response_body = resp
        .text()
        .await
        .with_context(|| format!("read body of {url}"))
        .map_err(|e| format!("{e:#}"))?;

    if !status.is_success() {
        return Err(format!(
            "backend returned {status} for {path}: {response_body}"
        ));
    }
    let value: Value = serde_json::from_str(&response_body)
        .with_context(|| format!("parse JSON body of {url}: `{response_body}`"))
        .map_err(|e| format!("{e:#}"))?;
    Ok(value)
}

/// S350 / PR-39 (U5) — PATCH sibling of [`forward_put`]. Used by the
/// operator material-grade override (`PATCH /api/quote-pricing-jobs/
/// :quote_id`). Same body+error shape as PUT/POST; only the HTTP method
/// differs (PATCH for a partial single-field edit). The non-2xx arm
/// surfaces the backend's typed `{ error, ... }` body verbatim in the
/// wrapped string so the SPA can branch on `MaterialNotInCatalogue`
/// (400) vs `JobNotEditable` (409).
async fn forward_patch(
    state: &State<'_, AppState>,
    path: &str,
    body: Value,
) -> Result<Value, String> {
    let (url, token, client) = {
        let guard = state.backend.lock().await;
        let backend = guard
            .as_ref()
            .ok_or_else(|| "backend not ready yet — wait a moment and retry".to_string())?;
        (
            format!("{}{}", backend.url, path),
            backend.session_token.clone(),
            backend.client.clone(),
        )
    };

    let resp = client
        .patch(&url)
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("HTTPS PATCH {url}"))
        .map_err(|e| format!("{e:#}"))?;

    let status = resp.status();
    let response_body = resp
        .text()
        .await
        .with_context(|| format!("read body of {url}"))
        .map_err(|e| format!("{e:#}"))?;

    if !status.is_success() {
        return Err(format!(
            "backend returned {status} for {path}: {response_body}"
        ));
    }
    let value: Value = serde_json::from_str(&response_body)
        .with_context(|| format!("parse JSON body of {url}: `{response_body}`"))
        .map_err(|e| format!("{e:#}"))?;
    Ok(value)
}

/// PR-54 / session-74 — DELETE sibling of [`forward_get`]. Used by
/// `/api/partners/:id` soft-deletes. The backend returns 204 (empty
/// body) on the happy path — there's no JSON to parse, so the helper
/// returns `Ok(())` rather than `Ok(Value::Null)`. The SPA's typed
/// wrapper mirrors this as `Promise<void>`.
async fn forward_delete(state: &State<'_, AppState>, path: &str) -> Result<(), String> {
    let (url, token, client) = {
        let guard = state.backend.lock().await;
        let backend = guard
            .as_ref()
            .ok_or_else(|| "backend not ready yet — wait a moment and retry".to_string())?;
        (
            format!("{}{}", backend.url, path),
            backend.session_token.clone(),
            backend.client.clone(),
        )
    };

    let resp = client
        .delete(&url)
        .bearer_auth(&token)
        .send()
        .await
        .with_context(|| format!("HTTPS DELETE {url}"))
        .map_err(|e| format!("{e:#}"))?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp
            .text()
            .await
            .unwrap_or_else(|_| "<no body>".to_string());
        return Err(format!("backend returned {status} for {path}: {body}"));
    }
    Ok(())
}

/// PR-72 / session-94 — JSON-returning DELETE sibling of
/// [`forward_delete`]. The bank-account DELETE route returns 200 +
/// the full updated collection (so the SPA re-renders the list view
/// from one source of truth without a second GET roundtrip). Pre-PR-72
/// the only DELETE seam was partner soft-delete (204 No Content), so
/// the existing helper's `Ok(())` return shape did not generalise.
async fn forward_delete_returning_json(
    state: &State<'_, AppState>,
    path: &str,
) -> Result<Value, String> {
    let (url, token, client) = {
        let guard = state.backend.lock().await;
        let backend = guard
            .as_ref()
            .ok_or_else(|| "backend not ready yet — wait a moment and retry".to_string())?;
        (
            format!("{}{}", backend.url, path),
            backend.session_token.clone(),
            backend.client.clone(),
        )
    };

    let resp = client
        .delete(&url)
        .bearer_auth(&token)
        .send()
        .await
        .with_context(|| format!("HTTPS DELETE {url}"))
        .map_err(|e| format!("{e:#}"))?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .with_context(|| format!("read body of {url}"))
        .map_err(|e| format!("{e:#}"))?;

    if !status.is_success() {
        return Err(format!("backend returned {status} for {path}: {body}"));
    }
    let value: Value = serde_json::from_str(&body)
        .with_context(|| format!("parse JSON body of {url}: `{body}`"))
        .map_err(|e| format!("{e:#}"))?;
    Ok(value)
}

/// PR-72 / session-94 — defence-in-depth path-parameter validator for
/// the `:id` segment on bank-account routes. The `bnk_<26-char-ULID>`
/// id is 30 chars total, alphanumeric + `_`; mirrors
/// [`validate_partner_id`].
fn validate_bank_id(s: &str) -> anyhow::Result<()> {
    if s.is_empty() {
        anyhow::bail!("bank_id is empty");
    }
    if s.len() > 64 {
        anyhow::bail!("bank_id length {} exceeds 64", s.len());
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        anyhow::bail!("bank_id `{s}` contains characters outside [A-Za-z0-9_-]");
    }
    Ok(())
}

/// PR-54 / session-74 — minimal percent-encoder for the `?search=`
/// query-string value. Only operator-typed prefix needles flow through
/// here; the encoder covers the small set of bytes the operator might
/// realistically type (space, `&`, `=`, `#`, `?`, `+`, `%`) plus a
/// catch-all for any non-ASCII byte. Pulling in a dep just for this
/// would violate CLAUDE.md rule 2.
fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{:02X}", b));
            }
        }
    }
    out
}

/// PR-54 / session-74 — defence-in-depth path-parameter validator for
/// the `:id` segment on partner routes. Mirrors `validate_invoice_id`
/// (alphanumeric + `_` + `-`, capped at 64 chars) since the
/// `PartnerId` newtype is `prt_<26-char-ULID>` (30 chars total).
fn validate_partner_id(s: &str) -> anyhow::Result<()> {
    if s.is_empty() {
        anyhow::bail!("partner_id is empty");
    }
    if s.len() > 64 {
        anyhow::bail!("partner_id length {} exceeds 64", s.len());
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        anyhow::bail!("partner_id `{s}` contains characters outside [A-Za-z0-9_-]");
    }
    Ok(())
}

/// PR-91 — defence-in-depth path-parameter validator for the `:id`
/// segment on product routes. Mirrors [`validate_partner_id`] (the
/// `ProductId` newtype is `prd_<26-char-ULID>` — 30 chars total).
fn validate_product_id(s: &str) -> anyhow::Result<()> {
    if s.is_empty() {
        anyhow::bail!("product_id is empty");
    }
    if s.len() > 64 {
        anyhow::bail!("product_id length {} exceeds 64", s.len());
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        anyhow::bail!("product_id `{s}` contains characters outside [A-Za-z0-9_-]");
    }
    Ok(())
}

/// S232 / PR-228 — defence-in-depth validator for the `:id` segment on
/// work-order routes (`wo_<26-char-ULID>` — 30 chars total). Mirrors
/// `validate_product_id`.
fn validate_wo_id(s: &str) -> anyhow::Result<()> {
    if s.is_empty() {
        anyhow::bail!("wo_id is empty");
    }
    if s.len() > 64 {
        anyhow::bail!("wo_id length {} exceeds 64", s.len());
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        anyhow::bail!("wo_id `{s}` contains characters outside [A-Za-z0-9_-]");
    }
    Ok(())
}

/// S233 / PR-229 — defence-in-depth validator for `qa_<ULID>` and
/// `rop_<ULID>` ids on the QA / routing-op routes. Same ASCII-safe
/// charset as `validate_wo_id`; both id shapes ride a single
/// validator since the constraints are identical.
fn validate_qa_or_routing_op_id(s: &str) -> anyhow::Result<()> {
    if s.is_empty() {
        anyhow::bail!("id is empty");
    }
    if s.len() > 64 {
        anyhow::bail!("id length {} exceeds 64", s.len());
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        anyhow::bail!("id `{s}` contains characters outside [A-Za-z0-9_-]");
    }
    Ok(())
}

/// S281 / PR-266 — list email-relay queue rows (read-only operator
/// surface). Optional `state` filter (queued/sending/sent/failed) +
/// `limit` (default 100, capped 500 by the backend). The drain
/// daemon is the only writer; the SPA shows queue + last_error +
/// attempt counts.
#[tauri::command]
pub async fn list_email_relay_queue(
    state: State<'_, AppState>,
    state_filter: Option<String>,
    limit: Option<u32>,
) -> Result<Value, String> {
    let mut path = String::from("/api/email-relay/queue?");
    if let Some(s) = state_filter.as_deref() {
        path.push_str(&format!("state={}&", urlencode(s)));
    }
    if let Some(n) = limit {
        path.push_str(&format!("limit={n}"));
    }
    forward_get(&state, &path, true).await
}

/// S281 / PR-266 — read one email-relay queue row by id (the UUID
/// returned as `audit_id` on the 200 from `POST /api/internal/send-email`).
#[tauri::command]
pub async fn get_email_relay_row(
    state: State<'_, AppState>,
    row_id: String,
) -> Result<Value, String> {
    // Defence-in-depth: same alphanumeric+dash gate as invoice_id.
    if row_id.is_empty() || row_id.len() > 64 {
        return Err("row_id must be 1-64 chars".to_string());
    }
    if !row_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("row_id contains characters outside [A-Za-z0-9_-]".to_string());
    }
    let path = format!("/api/email-relay/queue/{row_id}");
    forward_get(&state, &path, true).await
}

/// Reject obviously malformed invoice ids before they reach the
/// backend. The backend itself has its own (looser) parsing — this
/// is defence in depth against a path-injection attempt from a
/// compromised SPA build (per the ADR-0004 §Adversarial-review
/// "semi-trusted frontend" framing).
fn validate_invoice_id(s: &str) -> anyhow::Result<()> {
    if s.is_empty() {
        anyhow::bail!("invoice_id is empty");
    }
    if s.len() > 64 {
        anyhow::bail!("invoice_id length {} exceeds 64", s.len());
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        anyhow::bail!("invoice_id `{s}` contains characters outside [A-Za-z0-9_-]");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_invoice_id_accepts_typical_prefixed_ulid() {
        // inv_<26-char Crockford-base32 ULID> is the standard shape.
        assert!(validate_invoice_id("inv_01ARZ3NDEKTSV4RRFFQ69G5FAV").is_ok());
    }

    #[test]
    fn validate_invoice_id_rejects_empty() {
        assert!(validate_invoice_id("").is_err());
    }

    #[test]
    fn validate_invoice_id_rejects_path_traversal() {
        assert!(validate_invoice_id("../etc/passwd").is_err());
        assert!(validate_invoice_id("inv/foo").is_err());
    }

    #[test]
    fn validate_invoice_id_rejects_url_metacharacters() {
        assert!(validate_invoice_id("inv?id=1").is_err());
        assert!(validate_invoice_id("inv#frag").is_err());
        assert!(validate_invoice_id("inv 01").is_err());
    }

    #[test]
    fn validate_invoice_id_rejects_overlong() {
        let s = "a".repeat(65);
        assert!(validate_invoice_id(&s).is_err());
    }

    #[test]
    fn validate_partner_id_accepts_typical_prefixed_ulid() {
        assert!(validate_partner_id("prt_01ARZ3NDEKTSV4RRFFQ69G5FAV").is_ok());
    }

    #[test]
    fn validate_product_id_accepts_typical_prefixed_ulid() {
        assert!(validate_product_id("prd_01ARZ3NDEKTSV4RRFFQ69G5FAV").is_ok());
    }

    #[test]
    fn validate_product_id_rejects_path_traversal() {
        assert!(validate_product_id("../etc/passwd").is_err());
        assert!(validate_product_id("prd/foo").is_err());
        assert!(validate_product_id("").is_err());
    }

    #[test]
    fn validate_partner_id_rejects_path_traversal() {
        assert!(validate_partner_id("../etc/passwd").is_err());
        assert!(validate_partner_id("prt/foo").is_err());
    }

    #[test]
    fn validate_bank_id_accepts_typical_prefixed_ulid() {
        // `bnk_<26-char-ULID>` (Crockford-base32 over SHA-256[..16]).
        assert!(validate_bank_id("bnk_01ARZ3NDEKTSV4RRFFQ69G5FAV").is_ok());
    }

    #[test]
    fn validate_bank_id_rejects_path_traversal() {
        assert!(validate_bank_id("../etc/passwd").is_err());
        assert!(validate_bank_id("bnk/foo").is_err());
        assert!(validate_bank_id("").is_err());
    }

    #[test]
    fn urlencode_preserves_unreserved_and_escapes_reserved() {
        // PR-54 — the operator types arbitrary text into the
        // typeahead; the encoder must keep alphanumerics + `-._~`
        // verbatim AND escape the bytes that would otherwise break
        // the query string parse on the backend.
        assert_eq!(urlencode("Alpha"), "Alpha");
        assert_eq!(urlencode("Alpha-1.2_3~"), "Alpha-1.2_3~");
        assert_eq!(urlencode("Alpha Bravo"), "Alpha%20Bravo");
        assert_eq!(urlencode("a&b=c"), "a%26b%3Dc");
        // Non-ASCII bytes (Hungarian operator name) escape one byte at
        // a time per UTF-8 — the backend's `urlencoding` round-trip
        // re-parses them as the original characters.
        assert_eq!(urlencode("Ágnes"), "%C3%81gnes");
    }
}
