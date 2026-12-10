//! ADR-0129 D19–D21 — the shop's tool library, the one source of the tools
//! FreeCAD is given.
//!
//! One row per tool on the machine, keyed by its T number (unique per
//! tenant). Rows are never deleted: programs record the tools they were made
//! with, so a tool that leaves the machine is deactivated. Every create and
//! update is one transaction on the shared `aberp_db::Handle` with its audit
//! entry, which reuses `quote.parameters_changed` with a self-describing
//! payload (`"catalogue": "cam_tools"`), the drilling-rates precedent (D21).

use anyhow::{anyhow, Context};
use duckdb::{params, Connection, OptionalExt};
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use ulid::Ulid;

use aberp_audit_ledger::{Actor, BinaryHash, EventKind, LedgerMeta, TenantId};

pub const KIND_DRILL: &str = "drill";
/// P2b. Centre-cutting is part of the name because the programs plunge.
pub const KIND_MILL: &str = "centre_cutting_end_mill";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CamTool {
    pub tool_id: String,
    pub tool_number: u32,
    pub kind: String,
    pub diameter_mm: f64,
    pub point_angle_deg: f64,
    pub spindle_rpm: u32,
    pub feed_mm_min: f64,
    pub peck_depth_mm: Option<f64>,
    pub description: String,
    pub active: bool,
    pub updated_by: String,
    pub updated_at_utc: String,
    /// End mills only.
    pub plunge_feed_mm_min: Option<f64>,
    pub step_down_mm: Option<f64>,
    pub max_depth_mm: Option<f64>,
}

/// Create / update body. `kind` defaults to drill.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CamToolInput {
    pub tool_number: u32,
    #[serde(default = "default_kind")]
    pub kind: String,
    pub diameter_mm: f64,
    pub point_angle_deg: f64,
    pub spindle_rpm: u32,
    pub feed_mm_min: f64,
    #[serde(default)]
    pub peck_depth_mm: Option<f64>,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default)]
    pub plunge_feed_mm_min: Option<f64>,
    #[serde(default)]
    pub step_down_mm: Option<f64>,
    #[serde(default)]
    pub max_depth_mm: Option<f64>,
}

fn default_kind() -> String {
    KIND_DRILL.to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, thiserror::Error)]
pub enum CamToolError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Conflict(String),
    #[error("no tool {0}")]
    NotFound(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Above zero, and not NaN.
fn positive(x: f64) -> bool {
    x.partial_cmp(&0.0) == Some(std::cmp::Ordering::Greater)
}

/// The runner's rules (request.py), checked before a row is written.
pub fn validate(input: &CamToolInput, max_spindle_rpm: u32) -> Result<(), String> {
    if input.kind != KIND_DRILL && input.kind != KIND_MILL {
        return Err(format!("tool kind {:?} is not supported", input.kind));
    }
    if !(1..=999).contains(&input.tool_number) {
        return Err("tool number must be 1 to 999".to_string());
    }
    if !(0.1..=100.0).contains(&input.diameter_mm) {
        return Err("diameter must be 0.1 to 100 mm".to_string());
    }
    if input.kind == KIND_DRILL && !(60.0..=180.0).contains(&input.point_angle_deg) {
        return Err("point angle must be 60 to 180°".to_string());
    }
    if input.kind == KIND_MILL {
        let at_least = |v: Option<f64>, min: f64| v.is_some_and(|x| x.is_finite() && x >= min);
        if !at_least(input.plunge_feed_mm_min, 0.1)
            || !at_least(input.step_down_mm, 0.05)
            || !at_least(input.max_depth_mm, 0.1)
        {
            return Err(
                "an end mill needs a plunge feed, a step down and a maximum depth".to_string(),
            );
        }
    }
    if input.spindle_rpm == 0 || input.spindle_rpm > max_spindle_rpm {
        return Err(format!(
            "spindle speed must be 1 to {max_spindle_rpm} rpm (the machine limit)"
        ));
    }
    if !positive(input.feed_mm_min) {
        return Err("feed must be above 0".to_string());
    }
    if let Some(p) = input.peck_depth_mm {
        if !positive(p) {
            return Err("peck depth must be above 0, or empty for no peck".to_string());
        }
    }
    if input.description.len() > 200 || input.description.contains(['(', ')']) {
        // The description becomes a Fanuc comment; parentheses would end it.
        return Err("description: at most 200 characters, no parentheses".to_string());
    }
    Ok(())
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS cam_tools (
    tool_id         TEXT PRIMARY KEY,
    tenant_id       TEXT NOT NULL,
    tool_number     INTEGER NOT NULL,
    kind            TEXT NOT NULL,
    diameter_mm     DOUBLE NOT NULL,
    point_angle_deg DOUBLE NOT NULL,
    spindle_rpm     INTEGER NOT NULL,
    feed_mm_min     DOUBLE NOT NULL,
    peck_depth_mm   DOUBLE,
    description     TEXT NOT NULL,
    active          BOOLEAN NOT NULL,
    updated_by      TEXT NOT NULL,
    updated_at_utc  TEXT NOT NULL
);
";

pub fn ensure_schema(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(SCHEMA)
        .context("ensure cam_tools schema")?;
    // P2b: a table made by P2a gains the end-mill columns.
    for col in ["plunge_feed_mm_min", "step_down_mm", "max_depth_mm"] {
        conn.execute_batch(&format!(
            "ALTER TABLE cam_tools ADD COLUMN IF NOT EXISTS {col} DOUBLE;"
        ))
        .context("ensure cam_tools end-mill columns")?;
    }
    Ok(())
}

const SELECT: &str =
    "SELECT tool_id, tool_number, kind, diameter_mm, point_angle_deg, spindle_rpm, \
     feed_mm_min, peck_depth_mm, description, active, updated_by, updated_at_utc, \
     plunge_feed_mm_min, step_down_mm, max_depth_mm FROM cam_tools";

fn row(r: &duckdb::Row) -> duckdb::Result<CamTool> {
    Ok(CamTool {
        tool_id: r.get(0)?,
        tool_number: r.get::<_, i64>(1)? as u32,
        kind: r.get(2)?,
        diameter_mm: r.get(3)?,
        point_angle_deg: r.get(4)?,
        spindle_rpm: r.get::<_, i64>(5)? as u32,
        feed_mm_min: r.get(6)?,
        peck_depth_mm: r.get(7)?,
        description: r.get(8)?,
        active: r.get(9)?,
        updated_by: r.get(10)?,
        updated_at_utc: r.get(11)?,
        plunge_feed_mm_min: r.get(12)?,
        step_down_mm: r.get(13)?,
        max_depth_mm: r.get(14)?,
    })
}

pub fn list_tools(conn: &Connection, tenant: &str) -> anyhow::Result<Vec<CamTool>> {
    let mut stmt = conn.prepare(&format!(
        "{SELECT} WHERE tenant_id = ?1 ORDER BY tool_number"
    ))?;
    let rows = stmt.query_map(params![tenant], row)?;
    Ok(rows.collect::<duckdb::Result<Vec<_>>>()?)
}

fn get_by_id(conn: &Connection, tenant: &str, id: &str) -> anyhow::Result<Option<CamTool>> {
    Ok(conn
        .query_row(
            &format!("{SELECT} WHERE tenant_id = ?1 AND tool_id = ?2"),
            params![tenant, id],
            row,
        )
        .optional()?)
}

fn number_taken(conn: &Connection, tenant: &str, n: u32, except: &str) -> anyhow::Result<bool> {
    let c: i64 = conn.query_row(
        "SELECT count(*) FROM cam_tools WHERE tenant_id = ?1 AND tool_number = ?2 AND tool_id <> ?3",
        params![tenant, i64::from(n), except],
        |r| r.get(0),
    )?;
    Ok(c > 0)
}

/// The tools a draft is made with (D20, P2b): the named T numbers, all of
/// which must be active, or every active tool when none are named. End mills
/// take part only when the draft mills something.
pub fn resolve_tools(
    conn: &Connection,
    tenant: &str,
    tool_numbers: &[u32],
    milling: bool,
) -> Result<(Vec<aberp_cam_wrapper::Drill>, Vec<aberp_cam_wrapper::Mill>), CamToolError> {
    ensure_schema(conn)?;
    let mut usable = list_tools(conn, tenant)?;
    usable.retain(|t| t.active && (t.kind == KIND_DRILL || (milling && t.kind == KIND_MILL)));
    for n in tool_numbers {
        if !usable.iter().any(|t| t.tool_number == *n) {
            let what = if milling { "tool" } else { "drill" };
            return Err(CamToolError::Invalid(format!(
                "T{n} is not an active {what} in the tool library"
            )));
        }
    }
    usable.retain(|t| tool_numbers.is_empty() || tool_numbers.contains(&t.tool_number));
    let (drills, mills): (Vec<_>, Vec<_>) = usable.into_iter().partition(|t| t.kind == KIND_DRILL);
    if milling && mills.is_empty() {
        return Err(CamToolError::Invalid(
            "milling needs an active end mill; add one to the tool library first".to_string(),
        ));
    }
    if !milling && drills.is_empty() {
        return Err(CamToolError::Invalid(
            "the tool library has no active drill; add the drills on the machine first".to_string(),
        ));
    }
    let drills = drills
        .into_iter()
        .map(|t| aberp_cam_wrapper::Drill {
            tool_number: t.tool_number,
            diameter_mm: t.diameter_mm,
            point_angle_deg: t.point_angle_deg,
            spindle_rpm: t.spindle_rpm,
            feed_mm_min: t.feed_mm_min,
            peck_depth_mm: t.peck_depth_mm,
        })
        .collect();
    let mills = mills
        .into_iter()
        .map(|t| {
            let need = |v: Option<f64>| {
                v.ok_or_else(|| anyhow!("end mill T{} has missing values", t.tool_number))
            };
            Ok(aberp_cam_wrapper::Mill {
                tool_number: t.tool_number,
                diameter_mm: t.diameter_mm,
                spindle_rpm: t.spindle_rpm,
                feed_mm_min: t.feed_mm_min,
                plunge_feed_mm_min: need(t.plunge_feed_mm_min)?,
                step_down_mm: need(t.step_down_mm)?,
                max_depth_mm: need(t.max_depth_mm)?,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok((drills, mills))
}

/// Who writes and where the audit goes.
pub struct ToolWriter<'a> {
    pub db: &'a aberp_db::Handle,
    pub tenant: TenantId,
    pub binary_hash: BinaryHash,
    pub operator: &'a str,
    pub max_spindle_rpm: u32,
}

fn now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

/// Create (`id == None`) or update a tool.
pub fn save_tool(
    w: &ToolWriter<'_>,
    id: Option<&str>,
    input: &CamToolInput,
) -> Result<CamTool, CamToolError> {
    validate(input, w.max_spindle_rpm).map_err(CamToolError::Invalid)?;
    let tenant = w.tenant.as_str();
    let mut guard = w.db.write().map_err(|e| anyhow!("shared writer: {e}"))?;
    aberp_audit_ledger::ensure_schema(&guard).context("ensure audit-ledger schema")?;
    ensure_schema(&guard)?;
    let tx = guard.transaction().context("begin cam_tools tx")?;
    let (tool_id, op) = match id {
        Some(id) => {
            if get_by_id(&tx, tenant, id)?.is_none() {
                return Err(CamToolError::NotFound(id.to_string()));
            }
            (id.to_string(), "cam_tool_update")
        }
        None => (format!("ctl_{}", Ulid::new()), "cam_tool_create"),
    };
    if number_taken(&tx, tenant, input.tool_number, &tool_id)? {
        return Err(CamToolError::Conflict(format!(
            "T{} is already in the library; edit that tool instead",
            input.tool_number
        )));
    }
    let at = now();
    let description = input.description.trim().to_string();
    if op == "cam_tool_create" {
        tx.execute(
            "INSERT INTO cam_tools (tool_id, tenant_id, tool_number, kind, diameter_mm, \
             point_angle_deg, spindle_rpm, feed_mm_min, peck_depth_mm, description, active, \
             updated_by, updated_at_utc, plunge_feed_mm_min, step_down_mm, max_depth_mm) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
            params![
                tool_id,
                tenant,
                i64::from(input.tool_number),
                input.kind,
                input.diameter_mm,
                input.point_angle_deg,
                i64::from(input.spindle_rpm),
                input.feed_mm_min,
                input.peck_depth_mm,
                description,
                input.active,
                w.operator,
                at,
                input.plunge_feed_mm_min,
                input.step_down_mm,
                input.max_depth_mm,
            ],
        )
        .context("insert cam_tools row")?;
    } else {
        tx.execute(
            "UPDATE cam_tools SET tool_number = ?1, kind = ?2, diameter_mm = ?3, \
             point_angle_deg = ?4, spindle_rpm = ?5, feed_mm_min = ?6, peck_depth_mm = ?7, \
             description = ?8, active = ?9, updated_by = ?10, updated_at_utc = ?11, \
             plunge_feed_mm_min = ?12, step_down_mm = ?13, max_depth_mm = ?14 \
             WHERE tenant_id = ?15 AND tool_id = ?16",
            params![
                i64::from(input.tool_number),
                input.kind,
                input.diameter_mm,
                input.point_angle_deg,
                i64::from(input.spindle_rpm),
                input.feed_mm_min,
                input.peck_depth_mm,
                description,
                input.active,
                w.operator,
                at,
                input.plunge_feed_mm_min,
                input.step_down_mm,
                input.max_depth_mm,
                tenant,
                tool_id,
            ],
        )
        .context("update cam_tools row")?;
    }
    let saved = get_by_id(&tx, tenant, &tool_id)?
        .ok_or_else(|| anyhow!("cam_tools row {tool_id} vanished mid-tx"))?;
    let payload = serde_json::json!({
        "catalogue": "cam_tools",
        "op": op,
        "snapshot": { "row": saved },
        "idempotency_key": Ulid::new().to_string(),
    });
    aberp_audit_ledger::append_in_tx(
        &tx,
        &LedgerMeta::new(w.tenant.clone(), w.binary_hash),
        EventKind::ParametersChanged,
        serde_json::to_vec(&payload).expect("serialize cam_tools audit payload"),
        Actor::from_local_cli(Ulid::new().to_string(), w.operator),
        None,
    )
    .map_err(|e| anyhow!("append cam_tools audit entry: {e}"))?;
    tx.commit().context("commit cam_tools tx")?;
    drop(guard);
    // Drafts are made from this row; report the save only once it is on disk
    // (ADR-0110), as program transitions are.
    w.db.durable_ack()
        .map_err(|e| anyhow!("cam tool save not durable: {e}"))?;
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> CamToolInput {
        CamToolInput {
            tool_number: 5,
            kind: KIND_DRILL.into(),
            diameter_mm: 8.0,
            point_angle_deg: 118.0,
            spindle_rpm: 2000,
            feed_mm_min: 120.0,
            peck_depth_mm: None,
            description: "HSS 8 mm".into(),
            active: true,
            plunge_feed_mm_min: None,
            step_down_mm: None,
            max_depth_mm: None,
        }
    }

    #[test]
    fn validation_follows_the_runner() {
        assert!(validate(&input(), 8000).is_ok());
        let bad = |f: &dyn Fn(&mut CamToolInput)| {
            let mut i = input();
            f(&mut i);
            validate(&i, 8000).unwrap_err()
        };
        assert!(bad(&|i| i.spindle_rpm = 9000).contains("8000"));
        assert!(bad(&|i| i.tool_number = 0).contains("tool number"));
        assert!(bad(&|i| i.point_angle_deg = 181.0).contains("point angle"));
        assert!(bad(&|i| i.feed_mm_min = 0.0).contains("feed"));
        assert!(bad(&|i| i.peck_depth_mm = Some(0.0)).contains("peck"));
        assert!(bad(&|i| i.description = "a (b)".into()).contains("parentheses"));
        assert!(bad(&|i| i.kind = "endmill".into()).contains("not supported"));
        assert!(bad(&|i| i.kind = KIND_MILL.into()).contains("maximum depth"));
    }
}
