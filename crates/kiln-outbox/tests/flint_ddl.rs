//! Flint embeds `Table::ddl` in its schema, which runs on every open of an
//! existing mailbox: the text must stay what Flint has always had (its
//! `SCHEMA_OPS`, copied here as it was before the move).

use kiln_outbox::Table;

const FLINT_SCHEMA_OPS: &str = "
CREATE TABLE IF NOT EXISTS ops (
  id INTEGER PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  payload TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending',
  attempts INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER NOT NULL,
  last_error TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_ops_due ON ops(state, next_attempt_at);
";

#[test]
fn flints_ops_table_is_byte_identical() {
    let t = Table { name: "ops", scope: "account_id", scope_references: Some("accounts(id) ON DELETE CASCADE") };
    assert_eq!(t.ddl(), FLINT_SCHEMA_OPS);
    assert_eq!(t.columns(), "id, account_id, kind, payload, state, attempts, next_attempt_at, last_error, created_at");
}
