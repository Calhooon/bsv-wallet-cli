use anyhow::Result;
use axum::{
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use bsv_wallet_toolbox::StorageSqlx;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use sqlx::{Column, Row, TypeInfo};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

use crate::server::{connections, AllowedOrigins};
use crate::store::refusal_hold::beside::{Beside, NOT_KEPT};

mod origins;

const HTML: &str = include_str!("../ui/index.html");

struct AppState {
    /// Every read, `/api/query`'s among them: opened read-only
    /// ([`read_only_pool`]), so the database refuses a write whatever the
    /// SQL's text.
    pool: SqlitePool,
    /// The store the origins view writes through (`store::origin_grants`,
    /// the module's own transactions on the store's writer).
    store: StorageSqlx,
    db_path: String,
}

/// The pool every read of the inspector uses (#440): each connection is
/// opened with `SQLITE_OPEN_READONLY` (`SqliteConnectOptions::read_only`),
/// so SQLite refuses any write (`attempt to write a readonly database`),
/// whatever the statement: a second statement after a `;`, a CTE before an
/// `INSERT`, a `PRAGMA` that writes. The open flag, not `PRAGMA query_only
/// = ON`, because sqlx runs every statement of a query's text and
/// `PRAGMA query_only = OFF` is itself a statement a query could send,
/// leaving its pooled connection writable; a connection's open flags no
/// SQL changes, and an `ATTACH` inherits them.
async fn read_only_pool(db_path: &str) -> Result<SqlitePool> {
    let reads = SqliteConnectOptions::new()
        .filename(db_path)
        .read_only(true)
        .busy_timeout(Duration::from_secs(5));
    Ok(SqlitePoolOptions::new().connect_with(reads).await?)
}

/// The inspector's state over the wallet's file: the store's handle for
/// the origins view's writes, opened first (its writer sets WAL), then
/// the read-only pool. A missing file is refused, never created; a store
/// whose chain word is not `chain`'s is refused by the same check and
/// text as every command's (#682). The inspector needs no root key; when
/// one is configured (`root_key`), a wallet's store that holds another
/// wallet is refused before it is made available, so no grant is written
/// to it.
async fn open(
    db_path: &str,
    chain: bsv_wallet_toolbox::Chain,
    root_key: Option<&str>,
) -> Result<AppState> {
    if !std::path::Path::new(db_path).is_file() {
        anyhow::bail!("no wallet database at {db_path}: the inspector opens an existing one");
    }
    let store = StorageSqlx::open(db_path)
        .await
        .map_err(bsv_wallet_cli::store::shared::not_opened(db_path))?;
    if bsv_wallet_cli::store::chain::has_settings_row(store.pool()).await? {
        bsv_wallet_cli::store::shared::require_wallet_of_configured(&store, db_path, root_key)
            .await?;
    }
    bsv_wallet_cli::store::chain::require_chain_if_made(&store, db_path, chain).await?;
    let pool = read_only_pool(db_path).await?;
    Ok(AppState {
        pool,
        store,
        db_path: db_path.to_string(),
    })
}

pub async fn run(
    db_path: &str,
    chain: bsv_wallet_toolbox::Chain,
    root_key: Option<&str>,
    port: u16,
    allowed: AllowedOrigins,
) -> Result<()> {
    let app = router(Arc::new(open(db_path, chain, root_key).await?), allowed);
    let addr = format!("127.0.0.1:{port}");
    println!("Wallet Inspector running at http://{addr}");
    // The served wallet's loop (#753): a head's size and time, an idle
    // connection's time and how many are open at once are bounded here as
    // there.
    let listener = TcpListener::bind(&addr).await?;
    connections::ready(false);
    connections::serve(listener, app, std::future::pending()).await;
    Ok(())
}

/// The inspector's routes, every one behind its admission
/// ([`inspector_word`]); the origins view's writes behind its own page's
/// too (`origins::write_refusal`).
fn router(state: Arc<AppState>, allowed: AllowedOrigins) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/origins", get(index))
        .route("/api/tables", get(list_tables))
        .route("/api/tables/{name}", get(table_data))
        .route("/api/tables/{name}/schema", get(table_schema))
        .route("/api/stats", get(stats))
        .route("/api/query", post(query))
        .merge(origins::routes())
        .layer(middleware::from_fn_with_state(allowed, same_origin))
        .with_state(state)
}

/// The inspector's browser gate (#411), the served doors' rule on its own
/// routes: a call is admitted when its `Origin` is the inspector's own
/// (`http://` and the `Host` it was asked by) or one whose originator
/// `ALLOWED_ORIGINS` admits (the served doors' hostname scope). The one exemption: a `GET` or `HEAD` with no `Origin`, the only
/// requests a browser sends without one (its own page's reads, and a
/// command line's); a page of another origin cannot read their answers, as
/// the inspector answers no CORS. Every call must name a loopback `Host`,
/// so a page rebinding its name to this port is refused before any read.
async fn same_origin(
    State(allowed): State<AllowedOrigins>,
    request: Request,
    next: Next,
) -> Response {
    match inspector_word(request.method(), request.headers(), &allowed) {
        Ok(()) => {
            // The owner's own page, or a listed one: its answer is written
            // to its end whoever else connects.
            connections::vouch(&request);
            next.run(request).await
        }
        Err(why) => (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": why })),
        )
            .into_response(),
    }
}

fn inspector_word(
    method: &Method,
    headers: &HeaderMap,
    allowed: &AllowedOrigins,
) -> Result<(), String> {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let name = url::Url::parse(&format!("http://{host}"))
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    if !matches!(name.as_str(), "localhost" | "127.0.0.1" | "[::1]") {
        return Err(format!(
            "the inspector answers only a loopback Host, not {host:?}"
        ));
    }
    match headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        None if matches!(*method, Method::GET | Method::HEAD) => Ok(()),
        None => Err("Origin header is required".to_string()),
        Some(origin) if origin == format!("http://{host}") || allowed.admits_origin(origin) => {
            Ok(())
        }
        Some(origin) => Err(format!(
            "origin {origin} is neither the inspector's own nor in ALLOWED_ORIGINS"
        )),
    }
}

async fn index() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], HTML)
}

// ─── List tables with row counts ───

#[derive(Serialize)]
struct TableInfo {
    name: String,
    count: i64,
}

async fn list_tables(State(state): State<Arc<AppState>>) -> Json<Vec<TableInfo>> {
    let rows = sqlx::query("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_sqlx_%' ORDER BY name")
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();

    let mut tables = Vec::new();
    for row in rows {
        let name: String = row.get("name");
        let count_row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) as cnt FROM \"{}\"",
            name.replace('"', "")
        )))
        .fetch_one(&state.pool)
        .await;
        let count = count_row.map(|r| r.get::<i64, _>("cnt")).unwrap_or(0);
        tables.push(TableInfo { name, count });
    }
    Json(tables)
}

// ─── Table data with pagination ───

#[derive(Deserialize)]
struct TableQuery {
    page: Option<i64>,
    limit: Option<i64>,
    filter: Option<String>,
}

#[derive(Serialize)]
struct TableData {
    columns: Vec<String>,
    rows: Vec<serde_json::Map<String, serde_json::Value>>,
    total: i64,
}

async fn table_data(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Query(params): Query<TableQuery>,
) -> Result<Json<TableData>, StatusCode> {
    let safe_name = name.replace('"', "");
    let page = params.page.unwrap_or(1).max(1);
    let limit = params.limit.unwrap_or(50).min(1000);
    let offset = (page - 1) * limit;

    // Get total count
    let total = if let Some(filter) = &params.filter {
        if filter.is_empty() {
            count_table(&state.pool, &safe_name).await
        } else {
            // Filter: search all text columns for the filter string
            count_filtered(&state.pool, &safe_name, filter).await
        }
    } else {
        count_table(&state.pool, &safe_name).await
    };

    // Get rows
    let sql = if let Some(filter) = &params.filter {
        if filter.is_empty() {
            format!("SELECT * FROM \"{safe_name}\" LIMIT {limit} OFFSET {offset}")
        } else {
            let where_clause = build_filter_where(&state.pool, &safe_name, filter).await;
            format!("SELECT * FROM \"{safe_name}\" {where_clause} LIMIT {limit} OFFSET {offset}")
        }
    } else {
        format!("SELECT * FROM \"{safe_name}\" LIMIT {limit} OFFSET {offset}")
    };

    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .fetch_all(&state.pool)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let columns: Vec<String> = if let Some(first) = rows.first() {
        first
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect()
    } else {
        // No rows - get columns from schema
        get_column_names(&state.pool, &safe_name).await
    };

    let json_rows: Vec<serde_json::Map<String, serde_json::Value>> = rows
        .iter()
        .map(|row| {
            let mut map = serde_json::Map::new();
            for col in row.columns() {
                let name = col.name().to_string();
                let val = sqlite_value_to_json(row, col);
                map.insert(name, val);
            }
            map
        })
        .collect();

    Ok(Json(TableData {
        columns,
        rows: json_rows,
        total,
    }))
}

// ─── Table schema ───

#[derive(Serialize)]
struct ColumnInfo {
    name: String,
    col_type: String,
    pk: bool,
    notnull: bool,
    dflt_value: Option<String>,
}

async fn table_schema(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Json<Vec<ColumnInfo>> {
    let safe_name = name.replace('"', "");
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "PRAGMA table_info(\"{safe_name}\")"
    )))
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();

    let columns: Vec<ColumnInfo> = rows
        .iter()
        .map(|r| ColumnInfo {
            name: r.get("name"),
            col_type: r.get("type"),
            pk: r.get::<bool, _>("pk"),
            notnull: r.get::<bool, _>("notnull"),
            dflt_value: r.get("dflt_value"),
        })
        .collect();

    Json(columns)
}

// ─── Stats ───

#[derive(Serialize)]
struct BasketStats {
    name: String,
    sats: i64,
    utxos: i64,
}

#[derive(Serialize)]
struct WalletStats {
    balance: i64,
    utxo_count: i64,
    total_balance: i64,
    total_utxo_count: i64,
    baskets: Vec<BasketStats>,
    tx_count: i64,
    proven_tx_count: i64,
    certificate_count: i64,
    chain: String,
    identity_key: String,
    db_path: String,
    db_size: String,
}

/// Common WHERE clause for spendable outputs with valid transaction status. A
/// received payment no broadcaster has taken (`sending`, not ours) is held, and
/// so is a coin an open hold keeps (`?1`, [`Beside::outpoints`]), whatever its
/// column reads: `balance` leaves both out, and so does every sum here.
fn spendable_where() -> String {
    format!(
        "o.spendable = 1 \
         AND t.status IN ('completed', 'unproven', 'nosend', 'sending') \
         AND NOT (t.status = 'sending' AND t.is_outgoing = 0) \
         AND {NOT_KEPT}"
    )
}

async fn stats(
    State(state): State<Arc<AppState>>,
) -> Result<Json<WalletStats>, (StatusCode, String)> {
    let fault = |e: anyhow::Error| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    let kept = Beside::read(&state.pool).await.map_err(fault)?;
    let kept = kept.outpoints().map_err(fault)?;
    let spendable = spendable_where();
    // "default" basket balance — matches SDK's list_outputs(basket: "default")
    let balance_sql = format!(
        r"SELECT COALESCE(SUM(o.satoshis), 0) as v
        FROM outputs o
        JOIN transactions t ON o.transaction_id = t.transaction_id
        JOIN output_baskets b ON o.basket_id = b.basket_id
        WHERE {spendable} AND b.name = 'default' AND b.is_deleted = 0"
    );
    // Total across ALL baskets (including basketless outputs)
    let total_sql = format!(
        r"SELECT COALESCE(SUM(o.satoshis), 0) as v
        FROM outputs o
        JOIN transactions t ON o.transaction_id = t.transaction_id
        WHERE {spendable}"
    );
    let total_utxo_sql = format!(
        r"SELECT COUNT(*) as v
        FROM outputs o
        JOIN transactions t ON o.transaction_id = t.transaction_id
        WHERE {spendable}"
    );
    // Per-basket breakdown
    let basket_sql = format!(
        r"SELECT COALESCE(b.name, '(no basket)') as name,
                  COALESCE(SUM(o.satoshis), 0) as sats,
                  COUNT(*) as utxos
        FROM outputs o
        JOIN transactions t ON o.transaction_id = t.transaction_id
        LEFT JOIN output_baskets b ON o.basket_id = b.basket_id
        WHERE {spendable}
        GROUP BY b.name
        ORDER BY sats DESC"
    );

    let balance = query_beside(&state.pool, &balance_sql, &kept).await;
    let total_balance = query_beside(&state.pool, &total_sql, &kept).await;
    let total_utxo_count = query_beside(&state.pool, &total_utxo_sql, &kept).await;
    let utxo_count = total_utxo_count; // header pill shows total
    let tx_count = query_i64(&state.pool, "SELECT COUNT(*) as v FROM transactions").await;
    let proven_tx_count = query_i64(&state.pool, "SELECT COUNT(*) as v FROM proven_txs").await;
    let certificate_count = query_i64(&state.pool, "SELECT COUNT(*) as v FROM certificates").await;

    let basket_rows = sqlx::query(sqlx::AssertSqlSafe(basket_sql))
        .bind(&kept)
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();
    let baskets: Vec<BasketStats> = basket_rows
        .iter()
        .map(|r| BasketStats {
            name: r.get("name"),
            sats: r.get("sats"),
            utxos: r.get("utxos"),
        })
        .collect();

    let chain = query_string(&state.pool, "SELECT chain as v FROM settings LIMIT 1").await;
    let identity_key = query_string(
        &state.pool,
        "SELECT storage_identity_key as v FROM settings LIMIT 1",
    )
    .await;

    let db_size = std::fs::metadata(&state.db_path)
        .map(|m| format_bytes(m.len()))
        .unwrap_or_else(|_| "unknown".to_string());

    Ok(Json(WalletStats {
        balance,
        utxo_count,
        total_balance,
        total_utxo_count,
        baskets,
        tx_count,
        proven_tx_count,
        certificate_count,
        chain,
        identity_key,
        db_path: state.db_path.clone(),
        db_size,
    }))
}

// ─── Custom SQL query ───

#[derive(Deserialize)]
struct QueryReq {
    sql: String,
}

#[derive(Serialize)]
struct QueryRes {
    columns: Vec<String>,
    rows: Vec<serde_json::Map<String, serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

async fn query(State(state): State<Arc<AppState>>, Json(req): Json<QueryReq>) -> Json<QueryRes> {
    let sql = req.sql.trim();

    // A courtesy message, never the guard: the pool is read-only
    // (`read_only_pool`, #440), so a write the prefix lets through (a `;`
    // and a second statement, a CTE before an INSERT, a PRAGMA that
    // writes) is refused by the database itself.
    let upper = sql.to_uppercase();
    if !["SELECT", "WITH", "PRAGMA", "EXPLAIN"]
        .iter()
        .any(|p| upper.starts_with(p))
    {
        return Json(QueryRes {
            columns: vec![],
            rows: vec![],
            error: Some("Only SELECT, WITH, PRAGMA, and EXPLAIN queries are allowed".to_string()),
        });
    }

    // The caller's own text, on the read-only pool above.
    match sqlx::query(sqlx::AssertSqlSafe(sql.to_string()))
        .fetch_all(&state.pool)
        .await
    {
        Ok(rows) => {
            let columns: Vec<String> = rows
                .first()
                .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
                .unwrap_or_default();

            let json_rows = rows
                .iter()
                .map(|row| {
                    let mut map = serde_json::Map::new();
                    for col in row.columns() {
                        map.insert(col.name().to_string(), sqlite_value_to_json(row, col));
                    }
                    map
                })
                .collect();

            Json(QueryRes {
                columns,
                rows: json_rows,
                error: None,
            })
        }
        Err(e) => Json(QueryRes {
            columns: vec![],
            rows: vec![],
            error: Some(e.to_string()),
        }),
    }
}

// ─── Helpers ───

fn sqlite_value_to_json(
    row: &sqlx::sqlite::SqliteRow,
    col: &sqlx::sqlite::SqliteColumn,
) -> serde_json::Value {
    let type_name = col.type_info().name();
    let idx = col.ordinal();

    // Try integer first
    if let Ok(v) = row.try_get::<i64, _>(idx) {
        return serde_json::Value::Number(v.into());
    }
    if let Ok(v) = row.try_get::<f64, _>(idx) {
        return serde_json::json!(v);
    }
    if let Ok(v) = row.try_get::<String, _>(idx) {
        return serde_json::Value::String(v);
    }
    if let Ok(v) = row.try_get::<Vec<u8>, _>(idx) {
        // Display blob as hex (truncated for readability)
        let hex = hex::encode(&v);
        if hex.len() > 64 {
            return serde_json::Value::String(format!("{}... ({} bytes)", &hex[..64], v.len()));
        }
        return serde_json::Value::String(hex);
    }
    if let Ok(v) = row.try_get::<bool, _>(idx) {
        return serde_json::Value::Bool(v);
    }

    // Check for NULL
    let _ = type_name;
    serde_json::Value::Null
}

async fn count_table(pool: &SqlitePool, table: &str) -> i64 {
    query_i64(pool, &format!("SELECT COUNT(*) as v FROM \"{table}\"")).await
}

async fn count_filtered(pool: &SqlitePool, table: &str, filter: &str) -> i64 {
    let where_clause = build_filter_where(pool, table, filter).await;
    query_i64(
        pool,
        &format!("SELECT COUNT(*) as v FROM \"{table}\" {where_clause}"),
    )
    .await
}

async fn build_filter_where(pool: &SqlitePool, table: &str, filter: &str) -> String {
    let cols = get_column_names(pool, table).await;
    if cols.is_empty() {
        return String::new();
    }
    let conditions: Vec<String> = cols
        .iter()
        .map(|c| {
            format!(
                "CAST(\"{}\" AS TEXT) LIKE '%{}%'",
                c.replace('"', ""),
                filter.replace('\'', "''")
            )
        })
        .collect();
    format!("WHERE {}", conditions.join(" OR "))
}

async fn get_column_names(pool: &SqlitePool, table: &str) -> Vec<String> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "PRAGMA table_info(\"{table}\")"
    )))
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .iter()
    .map(|r| r.get("name"))
    .collect()
}

async fn query_i64(pool: &SqlitePool, sql: &str) -> i64 {
    query_beside(pool, sql, "[]").await
}

/// [`query_i64`] with `?1`, where `sql` names it, the coins the holds keep.
async fn query_beside(pool: &SqlitePool, sql: &str, kept: &str) -> i64 {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_string()))
        .bind(kept)
        .fetch_one(pool)
        .await
        .map(|r| r.get::<i64, _>("v"))
        .unwrap_or(0)
}

async fn query_string(pool: &SqlitePool, sql: &str) -> String {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_string()))
        .fetch_one(pool)
        .await
        .map(|r| r.get::<String, _>("v"))
        .unwrap_or_default()
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests;
