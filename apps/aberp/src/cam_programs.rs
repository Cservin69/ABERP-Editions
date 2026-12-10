//! ADR-0129 P1 — stored CNC programs and their release ceremony.
//!
//! A program made by the FreeCAD runner (`aberp-cam-wrapper`) is stored here
//! as a DRAFT. Nothing in ABERP treats a draft as runnable. It becomes
//! `released` only through the steps ADR-0129 D4 lays down, each one a person
//! with the `cam-release` clearance (D10):
//!
//! ```text
//! draft ──dry run──▶ dry_run_recorded ──sign──▶ released_first_article
//!   ▲                      │                          │        │
//!   │                      │ withdraw                 │ first article passed
//!   └──────────────────────┴──── first article failed ┘        ▼
//!   └──────────────────────────────── withdraw ─────────── released
//! ```
//!
//! # Storage (D7)
//!
//! Program, STEP and FreeCAD job bytes live under the tenant's data
//! directory, `cam/blobs/<sha256>.<ext>.enc`, AES-256-GCM with the tenant's
//! CAD key (ADR-0083). The name IS the plaintext's SHA-256, and every read
//! re-hashes: a swapped or corrupted file fails loudly, never silently.
//!
//! # Writes
//!
//! Every write is ONE DuckDB transaction on the shared `aberp_db::Handle`
//! (ADR-0099): the row change, the `cam_program_events` row and the ledger
//! entries commit together or not at all. That makes the waiver module's
//! ledger-first ordering question moot here: a release whose ledger append
//! fails leaves no released row behind.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context};
use duckdb::{params, Connection, OptionalExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use ulid::Ulid;

use aberp_audit_ledger::{Actor, BinaryHash, EventKind, LedgerMeta, TenantId};
use aberp_compliance::access::{authorize, AccessSubject, RequiredClearance, SCOPE_CAM_RELEASE};
use aberp_digital_id::DigitalIdProvider;

use crate::cad_blob::CadBlobKey;

/// The `signed_record_kind` a program release is signed under (D9).
pub const SIGNED_RECORD_KIND: &str = "cam_program";

// ── Machine profile (D12) ───────────────────────────────────────────

/// The shipped DMG Mori / Fanuc profile. Its values are conservative
/// placeholders until read off the real machine; `verified` says which.
const SHIPPED_MACHINE_JSON: &str =
    include_str!("../../../python/aberp-cam/machines/dmg_mori_fanuc.json");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineProfileFile {
    pub name: String,
    pub control: String,
    pub max_spindle_rpm: u32,
    pub clearance_above_part_mm: f64,
    pub verified: bool,
    /// Cycle-time ESTIMATE only (D22); placeholders until measured.
    pub rapid_mm_min: f64,
    pub tool_change_s: f64,
    /// D31 — how the template expects the part to be held. Shown, not checked.
    #[serde(default)]
    pub setup_template: Vec<String>,
}

impl MachineProfileFile {
    pub fn estimate_params(&self) -> aberp_cam_wrapper::cycle_time::EstimateParams {
        aberp_cam_wrapper::cycle_time::EstimateParams {
            rapid_mm_min: self.rapid_mm_min,
            tool_change_s: self.tool_change_s,
        }
    }
}

/// The machine profile drafts are made against.
pub fn shipped_machine() -> MachineProfileFile {
    serde_json::from_str(SHIPPED_MACHINE_JSON)
        .expect("python/aberp-cam/machines/dmg_mori_fanuc.json is valid (pinned by test)")
}

// ── States ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CamState {
    Draft,
    DryRunRecorded,
    ReleasedFirstArticle,
    Released,
}

impl CamState {
    pub fn as_db_str(self) -> &'static str {
        match self {
            CamState::Draft => "draft",
            CamState::DryRunRecorded => "dry_run_recorded",
            CamState::ReleasedFirstArticle => "released_first_article",
            CamState::Released => "released",
        }
    }

    pub fn from_db_str(s: &str) -> Option<Self> {
        Some(match s {
            "draft" => CamState::Draft,
            "dry_run_recorded" => CamState::DryRunRecorded,
            "released_first_article" => CamState::ReleasedFirstArticle,
            "released" => CamState::Released,
            _ => return None,
        })
    }

    /// May this program be loaded for production? Only fully released.
    pub fn is_production(self) -> bool {
        self == CamState::Released
    }
}

impl fmt::Display for CamState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_db_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CamAction {
    DryRun,
    Release,
    FirstArticlePassed,
    FirstArticleFailed,
    Withdraw,
}

impl CamAction {
    pub fn as_str(self) -> &'static str {
        match self {
            CamAction::DryRun => "dry_run",
            CamAction::Release => "release",
            CamAction::FirstArticlePassed => "first_article_passed",
            CamAction::FirstArticleFailed => "first_article_failed",
            CamAction::Withdraw => "withdraw",
        }
    }
}

/// The whole state machine (D8). Pure; `None` means the action is refused
/// from that state.
pub fn next_state(from: CamState, action: CamAction) -> Option<CamState> {
    use CamAction as A;
    use CamState as S;
    match (from, action) {
        (S::Draft, A::DryRun) => Some(S::DryRunRecorded),
        (S::DryRunRecorded, A::Release) => Some(S::ReleasedFirstArticle),
        (S::ReleasedFirstArticle, A::FirstArticlePassed) => Some(S::Released),
        (S::ReleasedFirstArticle, A::FirstArticleFailed) => Some(S::Draft),
        (S::DryRunRecorded | S::ReleasedFirstArticle | S::Released, A::Withdraw) => Some(S::Draft),
        _ => None,
    }
}

// ── Errors ──────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum CamProgramError {
    #[error("no CNC program {0}")]
    NotFound(String),
    /// The operator lacks the `cam-release` clearance (recorded as a denial).
    #[error("access denied: operator lacks the cam-release clearance")]
    Denied,
    #[error("{action} is not allowed while the program is {state}")]
    IllegalTransition {
        state: CamState,
        action: &'static str,
    },
    #[error("{0}")]
    Invalid(String),
    /// Release refused for a reason the operator must act on (hash moved,
    /// checker failed, second person needed, …).
    #[error("release refused: {0}")]
    ReleaseRefused(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

type Result<T> = std::result::Result<T, CamProgramError>;

// ── Blob store (D7) ─────────────────────────────────────────────────

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Encrypted, content-addressed blobs for one tenant.
#[derive(Clone, Debug)]
pub struct CamBlobStore {
    root: PathBuf,
    key: CadBlobKey,
}

impl CamBlobStore {
    pub fn new(root: impl Into<PathBuf>, key: CadBlobKey) -> Self {
        Self {
            root: root.into(),
            key,
        }
    }

    /// `<tenant data dir>/cam/blobs`, next to the tenant DB.
    pub fn root_for_db(db_path: &Path) -> PathBuf {
        db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("cam")
            .join("blobs")
    }

    fn path(&self, sha: &str, ext: &str) -> PathBuf {
        self.root.join(format!("{sha}.{ext}.enc"))
    }

    /// Store `bytes`; returns their SHA-256. Idempotent: the same bytes are
    /// stored once.
    pub fn put(&self, bytes: &[u8], ext: &str) -> anyhow::Result<String> {
        let sha = sha256_hex(bytes);
        let dest = self.path(&sha, ext);
        if dest.exists() {
            // Already there; prove it is the same content before trusting it.
            self.get(&sha, ext)?;
            return Ok(sha);
        }
        std::fs::create_dir_all(&self.root)
            .with_context(|| format!("create {}", self.root.display()))?;
        let tmp = self.root.join(format!(".{sha}.{ext}.{}.tmp", Ulid::new()));
        std::fs::write(&tmp, self.key.encrypt(bytes)?)
            .with_context(|| format!("write {}", tmp.display()))?;
        std::fs::rename(&tmp, &dest).with_context(|| format!("rename to {}", dest.display()))?;
        Ok(sha)
    }

    /// Read and decrypt; refuses plaintext files and content whose hash is
    /// not its name.
    pub fn get(&self, sha: &str, ext: &str) -> anyhow::Result<Vec<u8>> {
        let path = self.path(sha, ext);
        let on_disk = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        let opened = self.key.open(&on_disk)?;
        if opened.was_legacy_plaintext {
            return Err(anyhow!(
                "{} is not encrypted; CAM blobs are never stored in the clear",
                path.display()
            ));
        }
        let got = sha256_hex(&opened.plaintext);
        if got != sha {
            return Err(anyhow!(
                "{} decrypts to content with SHA-256 {got}, not {sha}",
                path.display()
            ));
        }
        Ok(opened.plaintext)
    }
}

// ── Schema ──────────────────────────────────────────────────────────

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS cam_programs (
    program_id              TEXT PRIMARY KEY,
    tenant_id               TEXT NOT NULL,
    program_sha256          TEXT NOT NULL,
    program_number          INTEGER NOT NULL,
    step_sha256             TEXT NOT NULL,
    step_filename           TEXT NOT NULL,
    job_sha256              TEXT,
    machine_name            TEXT NOT NULL,
    machine_verified        BOOLEAN NOT NULL,
    freecad_version         TEXT NOT NULL,
    request_json            TEXT NOT NULL,
    holes_json              TEXT NOT NULL,
    bores_not_drilled_json  TEXT NOT NULL,
    work_order_id           TEXT,
    state                   TEXT NOT NULL,
    created_by              TEXT NOT NULL,
    created_at_utc          TEXT NOT NULL,
    cycle_time_json         TEXT,
    milling_json            TEXT
);
CREATE TABLE IF NOT EXISTS cam_program_events (
    event_id         TEXT PRIMARY KEY,
    tenant_id        TEXT NOT NULL,
    program_id       TEXT NOT NULL,
    action           TEXT NOT NULL,
    from_state       TEXT NOT NULL,
    to_state         TEXT NOT NULL,
    operator_user_id TEXT NOT NULL,
    detail_json      TEXT NOT NULL,
    at_utc           TEXT NOT NULL
);
";

/// Idempotent `CREATE TABLE IF NOT EXISTS` for both CAM tables. Laid down
/// in both editions (an empty table changes nothing); only a Defense build
/// writes to them (D6).
pub fn ensure_schema(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(SCHEMA)
        .context("ensure cam_programs schema")?;
    // P2a (D22) — a table made by P1a gains the estimate column.
    conn.execute_batch("ALTER TABLE cam_programs ADD COLUMN IF NOT EXISTS cycle_time_json TEXT;")
        .context("ensure cam_programs cycle time column")?;
    conn.execute_batch("ALTER TABLE cam_programs ADD COLUMN IF NOT EXISTS milling_json TEXT;")
        .context("ensure cam_programs schema")?;
    Ok(())
}

// ── Records ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CamProgram {
    pub program_id: String,
    pub program_sha256: String,
    pub program_number: u32,
    pub step_sha256: String,
    pub step_filename: String,
    pub job_sha256: Option<String>,
    pub machine_name: String,
    pub machine_verified: bool,
    pub freecad_version: String,
    pub request: serde_json::Value,
    pub holes: serde_json::Value,
    pub bores_not_drilled: serde_json::Value,
    pub work_order_id: Option<String>,
    pub state: CamState,
    pub created_by: String,
    pub created_at_utc: String,
    /// D22 — estimate from the posted program; `None` on rows made before P2a.
    pub cycle_time: Option<aberp_cam_wrapper::cycle_time::CycleTimeEstimate>,
    /// P2b — what is milled and what was left; `None` on older rows.
    pub milling: Option<aberp_cam_wrapper::Milling>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CamProgramEvent {
    pub event_id: String,
    pub action: String,
    pub from_state: String,
    pub to_state: String,
    pub operator_user_id: String,
    pub detail: serde_json::Value,
    pub at_utc: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CamProgramDetail {
    #[serde(flatten)]
    pub program: CamProgram,
    pub events: Vec<CamProgramEvent>,
}

const SELECT_PROGRAM: &str = "SELECT program_id, program_sha256, program_number, step_sha256, \
     step_filename, job_sha256, machine_name, machine_verified, freecad_version, request_json, \
     holes_json, bores_not_drilled_json, work_order_id, state, created_by, created_at_utc, \
     cycle_time_json, milling_json FROM cam_programs";

fn json_col(s: String) -> serde_json::Value {
    serde_json::from_str(&s).unwrap_or(serde_json::Value::Null)
}

fn row_to_program(r: &duckdb::Row) -> duckdb::Result<CamProgram> {
    let state: String = r.get(13)?;
    Ok(CamProgram {
        program_id: r.get(0)?,
        program_sha256: r.get(1)?,
        program_number: r.get::<_, i64>(2)? as u32,
        step_sha256: r.get(3)?,
        step_filename: r.get(4)?,
        job_sha256: r.get(5)?,
        machine_name: r.get(6)?,
        machine_verified: r.get(7)?,
        freecad_version: r.get(8)?,
        request: json_col(r.get(9)?),
        holes: json_col(r.get(10)?),
        bores_not_drilled: json_col(r.get(11)?),
        work_order_id: r.get(12)?,
        // A state string this build does not know reads as draft: the most
        // restrictive reading, never a release.
        state: CamState::from_db_str(&state).unwrap_or(CamState::Draft),
        created_by: r.get(14)?,
        created_at_utc: r.get(15)?,
        cycle_time: r
            .get::<_, Option<String>>(16)?
            .and_then(|j| serde_json::from_str(&j).ok()),
        milling: r
            .get::<_, Option<String>>(17)?
            .and_then(|j| serde_json::from_str(&j).ok()),
    })
}

pub fn list_programs(conn: &Connection, tenant: &str) -> anyhow::Result<Vec<CamProgram>> {
    let mut stmt = conn.prepare(&format!(
        "{SELECT_PROGRAM} WHERE tenant_id = ?1 ORDER BY created_at_utc DESC, program_id DESC"
    ))?;
    let rows = stmt.query_map(params![tenant], row_to_program)?;
    Ok(rows.collect::<duckdb::Result<Vec<_>>>()?)
}

pub fn get_program(
    conn: &Connection,
    tenant: &str,
    program_id: &str,
) -> anyhow::Result<Option<CamProgram>> {
    Ok(conn
        .query_row(
            &format!("{SELECT_PROGRAM} WHERE tenant_id = ?1 AND program_id = ?2"),
            params![tenant, program_id],
            row_to_program,
        )
        .optional()?)
}

pub fn list_events(
    conn: &Connection,
    tenant: &str,
    program_id: &str,
) -> anyhow::Result<Vec<CamProgramEvent>> {
    let mut stmt = conn.prepare(
        "SELECT event_id, action, from_state, to_state, operator_user_id, detail_json, at_utc \
         FROM cam_program_events WHERE tenant_id = ?1 AND program_id = ?2 \
         ORDER BY at_utc, event_id",
    )?;
    let rows = stmt.query_map(params![tenant, program_id], |r| {
        Ok(CamProgramEvent {
            event_id: r.get(0)?,
            action: r.get(1)?,
            from_state: r.get(2)?,
            to_state: r.get(3)?,
            operator_user_id: r.get(4)?,
            detail: json_col(r.get(5)?),
            at_utc: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<duckdb::Result<Vec<_>>>()?)
}

pub fn get_detail(
    conn: &Connection,
    tenant: &str,
    program_id: &str,
) -> anyhow::Result<Option<CamProgramDetail>> {
    let Some(program) = get_program(conn, tenant, program_id)? else {
        return Ok(None);
    };
    let events = list_events(conn, tenant, program_id)?;
    Ok(Some(CamProgramDetail { program, events }))
}

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

// ── Context shared by every write ───────────────────────────────────

/// What every write needs: the shared DB, who the tenant is, the build hash
/// for the ledger, the identity layer and the blob store.
pub struct CamCtx<'a> {
    pub db: &'a aberp_db::Handle,
    pub tenant: TenantId,
    pub binary_hash: BinaryHash,
    pub identity: &'a dyn DigitalIdProvider,
    pub blobs: &'a CamBlobStore,
}

fn append(
    tx: &duckdb::Transaction<'_>,
    ctx: &CamCtx<'_>,
    operator: &str,
    kind: EventKind,
    payload: serde_json::Value,
    idempotency: Option<String>,
) -> anyhow::Result<()> {
    let meta = LedgerMeta::new(ctx.tenant.clone(), ctx.binary_hash);
    let name = kind.as_str();
    aberp_audit_ledger::append_in_tx(
        tx,
        &meta,
        kind,
        serde_json::to_vec(&payload).expect("serialize cam payload"),
        Actor::from_local_cli(Ulid::new().to_string(), operator),
        idempotency,
    )
    .map_err(|e| anyhow!("append {name} audit entry: {e}"))?;
    Ok(())
}

/// The current operator, cleared for `cam-release`, or a recorded denial.
fn cleared_operator(ctx: &CamCtx<'_>, program_id: &str) -> Result<aberp_digital_id::DigitalId> {
    let identity = ctx
        .identity
        .current_operator()
        .map_err(|e| anyhow!("digital identity unavailable: {e}"))?;
    let subject = AccessSubject::new(identity.id.clone(), identity.scope.clone());
    let decision = authorize(&subject, &RequiredClearance::of(&[SCOPE_CAM_RELEASE]));
    if decision.is_granted() {
        return Ok(identity);
    }
    let mut guard = ctx.db.write().map_err(|e| anyhow!("shared writer: {e}"))?;
    aberp_audit_ledger::ensure_schema(&guard).context("ensure audit-ledger schema")?;
    let tx = guard.transaction().context("begin cam denial tx")?;
    crate::e_signature::append_access_denied_in_tx(
        &tx,
        &LedgerMeta::new(ctx.tenant.clone(), ctx.binary_hash),
        Actor::from_local_cli(Ulid::new().to_string(), &identity.id),
        &identity.id,
        SIGNED_RECORD_KIND,
        program_id,
        decision.reason_str(),
    )?;
    tx.commit().context("commit cam denial tx")?;
    Err(CamProgramError::Denied)
}

/// Apply one state change in ONE transaction: ledger entry, event row, state
/// column. `extra` runs inside the same tx before the commit (the release
/// uses it to add its signature entries).
#[allow(clippy::too_many_arguments)]
fn transition(
    ctx: &CamCtx<'_>,
    program_id: &str,
    expected_from: CamState,
    action: CamAction,
    operator: &str,
    detail: serde_json::Value,
    extra: impl FnOnce(&duckdb::Transaction<'_>, &CamProgram) -> anyhow::Result<()>,
) -> Result<CamProgram> {
    let to = next_state(expected_from, action).ok_or(CamProgramError::IllegalTransition {
        state: expected_from,
        action: action.as_str(),
    })?;
    let mut guard = ctx.db.write().map_err(|e| anyhow!("shared writer: {e}"))?;
    aberp_audit_ledger::ensure_schema(&guard).context("ensure audit-ledger schema")?;
    ensure_schema(&guard)?;
    let tx = guard.transaction().context("begin cam transition tx")?;
    // Re-read inside the tx: the state the caller checked may have moved.
    let program = get_program(&tx, ctx.tenant.as_str(), program_id)?
        .ok_or_else(|| CamProgramError::NotFound(program_id.to_string()))?;
    if program.state != expected_from {
        return Err(CamProgramError::IllegalTransition {
            state: program.state,
            action: action.as_str(),
        });
    }
    let at = now_rfc3339();
    extra(&tx, &program)?;
    append(
        &tx,
        ctx,
        operator,
        EventKind::CamProgramStateChanged,
        serde_json::json!({
            "program_id": program.program_id,
            "program_sha256": program.program_sha256,
            "from_state": expected_from.as_db_str(),
            "to_state": to.as_db_str(),
            "action": action.as_str(),
            "detail": detail,
            "operator_user_id": operator,
        }),
        None,
    )?;
    tx.execute(
        "INSERT INTO cam_program_events (event_id, tenant_id, program_id, action, from_state, \
         to_state, operator_user_id, detail_json, at_utc) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            format!("camev_{}", Ulid::new()),
            ctx.tenant.as_str(),
            program.program_id,
            action.as_str(),
            expected_from.as_db_str(),
            to.as_db_str(),
            operator,
            detail.to_string(),
            at,
        ],
    )
    .context("insert cam_program_events row")?;
    tx.execute(
        "UPDATE cam_programs SET state = ?1 WHERE tenant_id = ?2 AND program_id = ?3",
        params![to.as_db_str(), ctx.tenant.as_str(), program.program_id],
    )
    .context("update cam_programs state")?;
    tx.commit().context("commit cam transition tx")?;
    drop(guard);
    // A release (or its undoing) is reported only once it is on disk: the
    // guard's drop fsynced, and durable_ack claims that outcome (ADR-0110).
    ctx.db
        .durable_ack()
        .map_err(|e| anyhow!("cam transition not durable: {e}"))?;
    Ok(CamProgram {
        state: to,
        ..program
    })
}

fn load(ctx: &CamCtx<'_>, program_id: &str) -> Result<CamProgram> {
    let conn = ctx.db.read().map_err(|e| anyhow!("shared reader: {e}"))?;
    ensure_schema(&conn)?;
    get_program(&conn, ctx.tenant.as_str(), program_id)?
        .ok_or_else(|| CamProgramError::NotFound(program_id.to_string()))
}

// ── Draft ───────────────────────────────────────────────────────────

/// A program the runner made, ready to store.
pub struct NewDraft<'a> {
    pub program_bytes: &'a [u8],
    pub program_number: u32,
    pub step_bytes: &'a [u8],
    pub step_filename: &'a str,
    pub job_bytes: Option<&'a [u8]>,
    pub machine: &'a MachineProfileFile,
    pub freecad_version: &'a str,
    pub request: serde_json::Value,
    pub holes: serde_json::Value,
    pub bores_not_drilled: serde_json::Value,
    pub milling: aberp_cam_wrapper::Milling,
    pub work_order_id: Option<&'a str>,
}

/// Store a draft: blobs first (content-addressed, so an orphan is harmless),
/// then the row and `cam.program_drafted` in one tx. The Fanuc checker runs
/// again here; a program that fails it is never stored.
pub fn store_draft(ctx: &CamCtx<'_>, d: NewDraft<'_>) -> Result<CamProgram> {
    let text = std::str::from_utf8(d.program_bytes)
        .map_err(|_| CamProgramError::Invalid("program is not UTF-8 text".to_string()))?;
    let violations = aberp_cam_wrapper::fanuc_check::check_program(text, d.program_number);
    if !violations.is_empty() {
        return Err(CamProgramError::Invalid(format!(
            "program fails the Fanuc check: {}",
            violations.join("; ")
        )));
    }
    let filename = d.step_filename.trim();
    if filename.is_empty() {
        return Err(CamProgramError::Invalid(
            "step_filename must not be empty".to_string(),
        ));
    }
    let operator = ctx
        .identity
        .current_operator()
        .map_err(|e| anyhow!("digital identity unavailable: {e}"))?;
    let program_sha = ctx.blobs.put(d.program_bytes, "nc")?;
    let step_sha = ctx.blobs.put(d.step_bytes, "step")?;
    let job_sha = d.job_bytes.map(|b| ctx.blobs.put(b, "fcstd")).transpose()?;

    let program = CamProgram {
        program_id: format!("cam_{}", Ulid::new()),
        program_sha256: program_sha,
        program_number: d.program_number,
        step_sha256: step_sha,
        step_filename: filename.to_string(),
        job_sha256: job_sha,
        machine_name: d.machine.name.clone(),
        machine_verified: d.machine.verified,
        freecad_version: d.freecad_version.to_string(),
        request: d.request,
        holes: d.holes,
        bores_not_drilled: d.bores_not_drilled,
        work_order_id: d
            .work_order_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        state: CamState::Draft,
        created_by: operator.id.clone(),
        created_at_utc: now_rfc3339(),
        cycle_time: Some(aberp_cam_wrapper::cycle_time::estimate(
            text,
            d.machine.estimate_params(),
        )),
        milling: Some(d.milling),
    };

    let mut guard = ctx.db.write().map_err(|e| anyhow!("shared writer: {e}"))?;
    aberp_audit_ledger::ensure_schema(&guard).context("ensure audit-ledger schema")?;
    ensure_schema(&guard)?;
    let tx = guard.transaction().context("begin cam draft tx")?;
    append(
        &tx,
        ctx,
        &operator.id,
        EventKind::CamProgramDrafted,
        serde_json::json!({
            "program_id": program.program_id,
            "program_sha256": program.program_sha256,
            "program_number": program.program_number,
            "step_sha256": program.step_sha256,
            "machine": program.machine_name,
            "machine_verified": program.machine_verified,
            "freecad_version": program.freecad_version,
            "hole_count": program.holes.as_array().map_or(0, Vec::len),
            "bores_not_drilled": program.bores_not_drilled.as_array().map_or(0, Vec::len),
            "milled": program.milling.as_ref().map_or(0, |m| m.milled.len()),
            "not_milled": program.milling.as_ref().map_or(0, |m| m.not_milled.len()),
            "work_order_id": program.work_order_id,
            "operator_user_id": operator.id,
        }),
        Some(format!("cam_program_drafted:{}", program.program_id)),
    )?;
    tx.execute(
        "INSERT INTO cam_programs (program_id, tenant_id, program_sha256, program_number, \
         step_sha256, step_filename, job_sha256, machine_name, machine_verified, freecad_version, \
         request_json, holes_json, bores_not_drilled_json, work_order_id, state, created_by, \
         created_at_utc, cycle_time_json, milling_json) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)",
        params![
            program.program_id,
            ctx.tenant.as_str(),
            program.program_sha256,
            i64::from(program.program_number),
            program.step_sha256,
            program.step_filename,
            program.job_sha256,
            program.machine_name,
            program.machine_verified,
            program.freecad_version,
            program.request.to_string(),
            program.holes.to_string(),
            program.bores_not_drilled.to_string(),
            program.work_order_id,
            CamState::Draft.as_db_str(),
            program.created_by,
            program.created_at_utc,
            program
                .cycle_time
                .as_ref()
                .map(|c| serde_json::to_string(c).expect("serialize cycle time")),
            program
                .milling
                .as_ref()
                .map(|m| serde_json::to_string(m).expect("serialize milling")),
        ],
    )
    .context("insert cam_programs row")?;
    tx.commit().context("commit cam draft tx")?;
    Ok(program)
}

// ── Dry run (D4.3) ──────────────────────────────────────────────────

/// The signer's record of the dry run on the target machine. Every check
/// must be `true`; `machine_limits_checked` is required while the machine
/// profile is unverified (D12) and recorded either way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DryRunInput {
    /// Which physical machine the dry run was on (as named in the shop).
    pub machine: String,
    /// Program checked in the control's graphic simulation.
    pub graphic_check: bool,
    /// Run with the work offset raised so the tool cut only air.
    pub air_cut: bool,
    /// Air cut in single block, with rapid and feed override reduced.
    pub single_block_reduced_overrides: bool,
    /// Tool lengths on the control match the program's tool list.
    pub tool_lengths_checked: bool,
    /// Spindle limit and clearance checked on the control (D12).
    #[serde(default)]
    pub machine_limits_checked: bool,
    #[serde(default)]
    pub notes: String,
}

pub fn validate_dry_run(
    input: &DryRunInput,
    machine_verified: bool,
) -> std::result::Result<(), String> {
    if input.machine.trim().is_empty() {
        return Err("name the machine the dry run was on".to_string());
    }
    let mut missing = Vec::new();
    if !input.graphic_check {
        missing.push("graphic check");
    }
    if !input.air_cut {
        missing.push("air cut");
    }
    if !input.single_block_reduced_overrides {
        missing.push("single block with reduced overrides");
    }
    if !input.tool_lengths_checked {
        missing.push("tool lengths checked");
    }
    if !machine_verified && !input.machine_limits_checked {
        missing.push("machine limits checked on the control (the machine profile is unverified)");
    }
    if !missing.is_empty() {
        return Err(format!("dry run incomplete: {}", missing.join(", ")));
    }
    if input.notes.len() > 2000 {
        return Err("notes must be at most 2000 characters".to_string());
    }
    Ok(())
}

pub fn record_dry_run(
    ctx: &CamCtx<'_>,
    program_id: &str,
    input: &DryRunInput,
) -> Result<CamProgram> {
    let program = load(ctx, program_id)?;
    let operator = cleared_operator(ctx, program_id)?;
    validate_dry_run(input, program.machine_verified).map_err(CamProgramError::Invalid)?;
    let mut detail = serde_json::to_value(input).map_err(anyhow::Error::from)?;
    detail["program_sha256"] = program.program_sha256.clone().into();
    detail["machine_verified"] = program.machine_verified.into();
    transition(
        ctx,
        program_id,
        program.state,
        CamAction::DryRun,
        &operator.id,
        detail,
        |_, _| Ok(()),
    )
}

// ── Release (D4.1, D4.2, D4.5, D13) ─────────────────────────────────

/// Read the `[cam] require_two_person = true|false` flag from seller.toml.
/// Absent file, section or key ⇒ `false` (D11).
pub fn parse_require_two_person(seller_toml: &str) -> bool {
    let mut in_cam = false;
    for raw in seller_toml.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            in_cam = line == "[cam]";
            continue;
        }
        if in_cam {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == "require_two_person" {
                    return v.trim() == "true";
                }
            }
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReleaseInput {
    /// The SHA-256 the signer reviewed. Release refuses if the stored program
    /// is anything else, so nobody signs bytes they did not see.
    pub program_sha256: String,
}

/// The record id a release signature covers: the program AND its bytes.
pub fn signed_record_id(program: &CamProgram) -> String {
    format!("{}@{}", program.program_id, program.program_sha256)
}

pub fn release(
    ctx: &CamCtx<'_>,
    program_id: &str,
    input: &ReleaseInput,
    require_two_person: bool,
) -> Result<CamProgram> {
    let program = load(ctx, program_id)?;
    if program.state != CamState::DryRunRecorded {
        return Err(CamProgramError::IllegalTransition {
            state: program.state,
            action: CamAction::Release.as_str(),
        });
    }
    let signer = cleared_operator(ctx, program_id)?;

    if input.program_sha256.trim() != program.program_sha256 {
        return Err(CamProgramError::ReleaseRefused(format!(
            "you reviewed {}, the stored program is {}",
            input.program_sha256.trim(),
            program.program_sha256
        )));
    }
    // D13 — re-check the STORED bytes, not what the runner said.
    let bytes = ctx
        .blobs
        .get(&program.program_sha256, "nc")
        .map_err(|e| CamProgramError::ReleaseRefused(format!("stored program unreadable: {e}")))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| CamProgramError::ReleaseRefused("stored program is not text".into()))?;
    let violations = aberp_cam_wrapper::fanuc_check::check_program(&text, program.program_number);
    if !violations.is_empty() {
        return Err(CamProgramError::ReleaseRefused(format!(
            "stored program fails the Fanuc check: {}",
            violations.join("; ")
        )));
    }

    // The dry run this release rests on: the latest one recorded.
    let conn = ctx.db.read().map_err(|e| anyhow!("shared reader: {e}"))?;
    let dry_run = list_events(&conn, ctx.tenant.as_str(), program_id)?
        .into_iter()
        .rev()
        .find(|e| e.action == CamAction::DryRun.as_str())
        .ok_or_else(|| CamProgramError::ReleaseRefused("no dry run is recorded".into()))?;
    drop(conn);
    if dry_run
        .detail
        .get("program_sha256")
        .and_then(|v| v.as_str())
        != Some(program.program_sha256.as_str())
    {
        return Err(CamProgramError::ReleaseRefused(
            "the dry run was recorded for different program bytes".into(),
        ));
    }
    if !program.machine_verified
        && dry_run.detail.get("machine_limits_checked") != Some(&serde_json::Value::Bool(true))
    {
        return Err(CamProgramError::ReleaseRefused(
            "the machine profile is unverified and the dry run did not confirm the machine limits"
                .into(),
        ));
    }
    let single_person = dry_run.operator_user_id == signer.id;
    if single_person && require_two_person {
        return Err(CamProgramError::ReleaseRefused(
            "this tenant requires two people: the dry run and the release must be signed by \
             different operators"
                .into(),
        ));
    }

    // Sign the program AND its bytes (D9).
    let record_id = signed_record_id(&program);
    let signature = ctx
        .identity
        .sign(&crate::e_signature::payload_to_sign(
            SIGNED_RECORD_KIND,
            &record_id,
        ))
        .map_err(|e| anyhow!("signature failed: {e}"))?;
    let ceremony = crate::e_signature::SignatureCeremonyRecord::assemble(
        &crate::e_signature::SignatureCeremonyInput {
            signed_record_kind: SIGNED_RECORD_KIND.to_string(),
            signed_record_id: record_id.clone(),
        },
        &signature.signer_id,
        &signer.display_name,
        &signature.algorithm,
        signature.signed_at_ms,
    )
    .map_err(|e| anyhow!("{e}"))?;

    let detail = serde_json::json!({
        "signed_record_id": record_id,
        "signature_algorithm": ceremony.signature_algorithm,
        "signed_at_ms": ceremony.signed_at_ms,
        "signer_display_name": ceremony.operator_display_name,
        "dry_run_event_id": dry_run.event_id,
        "dry_run_operator": dry_run.operator_user_id,
        "single_person": single_person,
        "machine_verified": program.machine_verified,
    });
    let tenant = ctx.tenant.clone();
    let bh = ctx.binary_hash;
    transition(
        ctx,
        program_id,
        CamState::DryRunRecorded,
        CamAction::Release,
        &signer.id,
        detail,
        |tx, _| {
            let meta = LedgerMeta::new(tenant.clone(), bh);
            crate::e_signature::append_access_granted_in_tx(
                tx,
                &meta,
                Actor::from_local_cli(Ulid::new().to_string(), &signer.id),
                &signer.id,
                SIGNED_RECORD_KIND,
                &record_id,
                aberp_compliance::access::GRANT_REASON,
            )?;
            crate::e_signature::append_signature_applied_in_tx(
                tx,
                &meta,
                Actor::from_local_cli(Ulid::new().to_string(), &ceremony.operator_user_id),
                &ceremony,
            )
        },
    )
}

// ── First article (D4.4) and withdraw ───────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FirstArticleInput {
    pub passed: bool,
    /// The inspection record that decided it (QC inspection id, report id).
    pub inspection_ref: String,
    #[serde(default)]
    pub notes: String,
}

pub fn decide_first_article(
    ctx: &CamCtx<'_>,
    program_id: &str,
    input: &FirstArticleInput,
) -> Result<CamProgram> {
    let program = load(ctx, program_id)?;
    let operator = cleared_operator(ctx, program_id)?;
    if input.inspection_ref.trim().is_empty() {
        return Err(CamProgramError::Invalid(
            "name the inspection that decided the first article".to_string(),
        ));
    }
    let action = if input.passed {
        CamAction::FirstArticlePassed
    } else {
        CamAction::FirstArticleFailed
    };
    transition(
        ctx,
        program_id,
        program.state,
        action,
        &operator.id,
        serde_json::json!({
            "passed": input.passed,
            "inspection_ref": input.inspection_ref.trim(),
            "notes": input.notes,
        }),
        |_, _| Ok(()),
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WithdrawInput {
    pub reason: String,
}

pub fn withdraw(ctx: &CamCtx<'_>, program_id: &str, input: &WithdrawInput) -> Result<CamProgram> {
    let program = load(ctx, program_id)?;
    let operator = cleared_operator(ctx, program_id)?;
    let reason = input.reason.trim();
    if reason.len() < 5 {
        return Err(CamProgramError::Invalid(
            "a withdrawal needs a reason (at least 5 characters)".to_string(),
        ));
    }
    transition(
        ctx,
        program_id,
        program.state,
        CamAction::Withdraw,
        &operator.id,
        serde_json::json!({ "reason": reason }),
        |_, _| Ok(()),
    )
}

/// The stored program bytes, re-hashed on read.
pub fn program_bytes(blobs: &CamBlobStore, program: &CamProgram) -> anyhow::Result<Vec<u8>> {
    blobs.get(&program.program_sha256, "nc")
}

/// Download name that says what the file is: `O1001_DRAFT_1a2b3c4d.nc`.
pub fn download_name(program: &CamProgram) -> String {
    let tag = match program.state {
        CamState::Released => "RELEASED",
        CamState::ReleasedFirstArticle => "FIRST-ARTICLE",
        CamState::DryRunRecorded | CamState::Draft => "DRAFT",
    };
    format!(
        "O{}_{tag}_{}.nc",
        program.program_number,
        &program.program_sha256[..8.min(program.program_sha256.len())]
    )
}

// ── Making a draft with FreeCAD (D14) ───────────────────────────────

/// `POST /api/cam/programs` body.
#[derive(Debug, Clone, Deserialize)]
pub struct GenerateInput {
    pub step_filename: String,
    /// The STEP file, base64 (standard alphabet).
    pub step_base64: String,
    pub program_number: u32,
    #[serde(default = "default_breakthrough")]
    pub through_breakthrough_mm: f64,
    /// T numbers from the tool library (D20); empty = every active drill
    /// (and end mill, when milling).
    #[serde(default)]
    pub tool_numbers: Vec<u32>,
    #[serde(default)]
    pub mill_pockets: bool,
    #[serde(default)]
    pub mill_outline: bool,
    #[serde(default)]
    pub outline_clear_of_clamps: bool,
    #[serde(default)]
    pub work_order_id: Option<String>,
}

fn default_breakthrough() -> f64 {
    1.0
}

/// Upper bound on an uploaded STEP (decoded). Generous for a machined part.
pub const MAX_STEP_BYTES: usize = 64 * 1024 * 1024;

/// Where FreeCAD and the runner script are: `ABERP_FREECAD_CMD` /
/// `ABERP_CAM_ENTRY`, else the macOS app bundle and this repository's
/// `python/aberp-cam/freecad_entry.py`.
pub fn default_runner() -> aberp_cam_wrapper::CamRunner {
    let freecad = std::env::var("ABERP_FREECAD_CMD").unwrap_or_else(|_| {
        "/Applications/FreeCAD.app/Contents/Resources/bin/freecadcmd".to_string()
    });
    let entry = std::env::var("ABERP_CAM_ENTRY").unwrap_or_else(|_| {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../python/aberp-cam/freecad_entry.py"
        )
        .to_string()
    });
    aberp_cam_wrapper::CamRunner::new(freecad, entry, aberp_cam_wrapper::PINNED_FREECAD_VERSION)
}

/// A draft could not be made. `Refused` is the runner saying no to this
/// part (operator-fixable: missing drill size, countersink, …).
#[derive(Debug, thiserror::Error)]
pub enum GenerateError {
    #[error("{0}")]
    Invalid(String),
    #[error("FreeCAD refused the part: {0}")]
    Refused(String),
    #[error(transparent)]
    Cam(#[from] aberp_cam_wrapper::CamError),
    #[error(transparent)]
    Store(#[from] CamProgramError),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Decode the STEP, store it encrypted, run FreeCAD on a private plaintext
/// copy in `work_root/<ulid>/` (deleted afterwards, whatever happens), and
/// store the result as a draft.
pub fn generate_draft(
    ctx: &CamCtx<'_>,
    runner: &aberp_cam_wrapper::CamRunner,
    work_root: &Path,
    input: &GenerateInput,
) -> std::result::Result<CamProgram, GenerateError> {
    use base64::Engine as _;
    let name = input.step_filename.trim();
    let lower = name.to_ascii_lowercase();
    if !(lower.ends_with(".step") || lower.ends_with(".stp")) {
        return Err(GenerateError::Invalid(
            "the part must be a STEP file (.step or .stp)".to_string(),
        ));
    }
    if name.contains('/') || name.contains('\\') {
        return Err(GenerateError::Invalid(
            "step_filename is a file name, not a path".to_string(),
        ));
    }
    let (drills, mills) = {
        let conn = ctx.db.read().map_err(|e| anyhow!("shared reader: {e}"))?;
        crate::cam_tools::resolve_tools(
            &conn,
            ctx.tenant.as_str(),
            &input.tool_numbers,
            input.mill_pockets || input.mill_outline,
        )
        .map_err(|e| match e {
            crate::cam_tools::CamToolError::Other(o) => GenerateError::Other(o),
            other => GenerateError::Invalid(other.to_string()),
        })?
    };
    let step = base64::engine::general_purpose::STANDARD
        .decode(input.step_base64.trim())
        .map_err(|e| GenerateError::Invalid(format!("step_base64 is not base64: {e}")))?;
    if step.is_empty() || step.len() > MAX_STEP_BYTES {
        return Err(GenerateError::Invalid(format!(
            "the STEP file must be 1 byte to {MAX_STEP_BYTES} bytes"
        )));
    }

    let machine = shipped_machine();
    let request = aberp_cam_wrapper::CamRequest {
        step_path: PathBuf::new(), // set below, inside the work directory
        program_number: input.program_number,
        through_breakthrough_mm: input.through_breakthrough_mm,
        machine: aberp_cam_wrapper::MachineProfile {
            name: machine.name.clone(),
            control: machine.control.clone(),
            max_spindle_rpm: machine.max_spindle_rpm,
            clearance_above_part_mm: machine.clearance_above_part_mm,
        },
        drills,
        mills,
        mill_pockets: input.mill_pockets,
        mill_outline: input.mill_outline,
        outline_clear_of_clamps: input.outline_clear_of_clamps,
    };

    let work = work_root.join(Ulid::new().to_string());
    std::fs::create_dir_all(work.join("out"))
        .with_context(|| format!("create {}", work.display()))?;
    let outcome = (|| {
        let step_path = work.join("part.step");
        std::fs::write(&step_path, &step).context("write the STEP work copy")?;
        let req = aberp_cam_wrapper::CamRequest {
            step_path,
            ..request.clone()
        };
        let draft = match runner.run(&req, &work.join("out")) {
            Ok(d) => d,
            Err(aberp_cam_wrapper::CamError::JobRefused(reason)) => {
                return Err(GenerateError::Refused(reason))
            }
            Err(e) => return Err(e.into()),
        };
        let program = std::fs::read(&draft.program_path).context("read program.nc")?;
        let job = std::fs::read(&draft.job_path).ok();
        let mut request_json = serde_json::to_value(&request).map_err(anyhow::Error::from)?;
        if let Some(o) = request_json.as_object_mut() {
            o.remove("step_path");
        }
        Ok(store_draft(
            ctx,
            NewDraft {
                program_bytes: &program,
                program_number: input.program_number,
                step_bytes: &step,
                step_filename: name,
                job_bytes: job.as_deref(),
                machine: &machine,
                freecad_version: &draft.freecad_version,
                request: request_json,
                holes: serde_json::to_value(&draft.holes).map_err(anyhow::Error::from)?,
                bores_not_drilled: serde_json::to_value(&draft.bores_not_drilled)
                    .map_err(anyhow::Error::from)?,
                milling: draft.milling,
                work_order_id: input.work_order_id.as_deref(),
            },
        )?)
    })();
    // The plaintext STEP and the work files never outlive the run.
    if let Err(e) = std::fs::remove_dir_all(&work) {
        tracing::warn!(error = %e, dir = %work.display(), "could not remove CAM work directory");
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_machine_is_exactly_d8() {
        use CamAction as A;
        use CamState as S;
        let states = [
            S::Draft,
            S::DryRunRecorded,
            S::ReleasedFirstArticle,
            S::Released,
        ];
        let actions = [
            A::DryRun,
            A::Release,
            A::FirstArticlePassed,
            A::FirstArticleFailed,
            A::Withdraw,
        ];
        let mut allowed = Vec::new();
        for s in states {
            for a in actions {
                if let Some(to) = next_state(s, a) {
                    allowed.push((s, a, to));
                }
            }
        }
        assert_eq!(
            allowed,
            vec![
                (S::Draft, A::DryRun, S::DryRunRecorded),
                (S::DryRunRecorded, A::Release, S::ReleasedFirstArticle),
                (S::DryRunRecorded, A::Withdraw, S::Draft),
                (S::ReleasedFirstArticle, A::FirstArticlePassed, S::Released),
                (S::ReleasedFirstArticle, A::FirstArticleFailed, S::Draft),
                (S::ReleasedFirstArticle, A::Withdraw, S::Draft),
                (S::Released, A::Withdraw, S::Draft),
            ]
        );
        // Nothing reaches `released` except a passed first article.
        assert!(allowed
            .iter()
            .filter(|(_, _, to)| *to == S::Released)
            .all(|(from, a, _)| *from == S::ReleasedFirstArticle && *a == A::FirstArticlePassed));
    }

    #[test]
    fn unknown_state_string_reads_as_draft() {
        assert_eq!(CamState::from_db_str("released?"), None);
        for s in [
            CamState::Draft,
            CamState::DryRunRecorded,
            CamState::ReleasedFirstArticle,
            CamState::Released,
        ] {
            assert_eq!(CamState::from_db_str(s.as_db_str()), Some(s));
        }
        assert!(CamState::Released.is_production());
        assert!(!CamState::ReleasedFirstArticle.is_production());
    }

    #[test]
    fn shipped_machine_is_unverified_and_conservative() {
        let m = shipped_machine();
        assert_eq!(m.control, "fanuc");
        assert!(!m.verified, "flip only when real values are entered (D12)");
        assert!(m.max_spindle_rpm <= 12_000);
        assert!(!m.verified, "a template must not claim to be verified");
        assert!(m.setup_template.iter().any(|s| s.contains("G54")));
        assert!(m.setup_template.iter().any(|s| s.contains("rotary")));
        assert!(m.clearance_above_part_mm >= 25.0);
    }

    fn dry(all: bool, limits: bool) -> DryRunInput {
        DryRunInput {
            machine: "DMG MORI #1".into(),
            graphic_check: true,
            air_cut: all,
            single_block_reduced_overrides: true,
            tool_lengths_checked: true,
            machine_limits_checked: limits,
            notes: String::new(),
        }
    }

    #[test]
    fn dry_run_needs_every_check() {
        assert!(validate_dry_run(&dry(true, true), false).is_ok());
        let e = validate_dry_run(&dry(false, true), false).unwrap_err();
        assert!(e.contains("air cut"), "{e}");
        let e = validate_dry_run(&dry(true, false), false).unwrap_err();
        assert!(e.contains("machine limits"), "{e}");
        // A verified profile no longer requires the statement.
        assert!(validate_dry_run(&dry(true, false), true).is_ok());
        let mut d = dry(true, true);
        d.machine = "  ".into();
        assert!(validate_dry_run(&d, false).is_err());
    }

    #[test]
    fn two_person_flag_parses_only_from_the_cam_section() {
        assert!(!parse_require_two_person(""));
        assert!(!parse_require_two_person(
            "[seller]\nrequire_two_person = true\n"
        ));
        assert!(parse_require_two_person(
            "[seller]\nname = \"x\"\n\n[cam]\nrequire_two_person = true # D11\n"
        ));
        assert!(!parse_require_two_person(
            "[cam]\nrequire_two_person = false\n"
        ));
    }

    #[test]
    fn blob_store_round_trips_and_refuses_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let store = CamBlobStore::new(dir.path(), CadBlobKey::from_bytes([3u8; 32]));
        let sha = store.put(b"%\nO1\nM30\n%\n", "nc").unwrap();
        assert_eq!(sha, sha256_hex(b"%\nO1\nM30\n%\n"));
        assert_eq!(store.get(&sha, "nc").unwrap(), b"%\nO1\nM30\n%\n");
        // Idempotent.
        assert_eq!(store.put(b"%\nO1\nM30\n%\n", "nc").unwrap(), sha);
        // Never in the clear on disk.
        let raw = std::fs::read(dir.path().join(format!("{sha}.nc.enc"))).unwrap();
        assert!(!raw.windows(3).any(|w| w == b"M30"));
        // A file whose content is not its name is refused.
        let other = store.put(b"%\nO2\nM30\n%\n", "nc").unwrap();
        std::fs::copy(
            dir.path().join(format!("{other}.nc.enc")),
            dir.path().join(format!("{sha}.nc.enc")),
        )
        .unwrap();
        assert!(store.get(&sha, "nc").is_err());
        // A plaintext file is refused.
        std::fs::write(
            dir.path().join(format!("{other}.nc.enc")),
            b"%\nO2\nM30\n%\n",
        )
        .unwrap();
        assert!(store.get(&other, "nc").is_err());
    }

    #[test]
    fn download_name_says_the_state() {
        let p = CamProgram {
            program_id: "cam_X".into(),
            program_sha256: "abcdef0123456789".into(),
            program_number: 1001,
            step_sha256: String::new(),
            step_filename: "p.step".into(),
            job_sha256: None,
            machine_name: "M".into(),
            machine_verified: false,
            freecad_version: "v".into(),
            request: serde_json::Value::Null,
            holes: serde_json::Value::Null,
            bores_not_drilled: serde_json::Value::Null,
            work_order_id: None,
            state: CamState::DryRunRecorded,
            created_by: "op".into(),
            created_at_utc: "t".into(),
            cycle_time: None,
            milling: None,
        };
        assert_eq!(download_name(&p), "O1001_DRAFT_abcdef01.nc");
        let released = CamProgram {
            state: CamState::Released,
            ..p
        };
        assert_eq!(download_name(&released), "O1001_RELEASED_abcdef01.nc");
    }
}
