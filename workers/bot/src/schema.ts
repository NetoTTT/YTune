// Generated from ../schema.sql (one statement per line). Keep both in sync.
export const SCHEMA: string[] = [
  `CREATE TABLE IF NOT EXISTS users (id INTEGER PRIMARY KEY, discord_id TEXT UNIQUE NOT NULL, name TEXT, public INTEGER NOT NULL DEFAULT 0, ver INTEGER NOT NULL DEFAULT 1, last_seq INTEGER NOT NULL DEFAULT 0, last_sync INTEGER NOT NULL DEFAULT 0, day INTEGER NOT NULL DEFAULT 0, day_count INTEGER NOT NULL DEFAULT 0, recovery_hash TEXT, created INTEGER NOT NULL, settings TEXT)`,
  `CREATE INDEX IF NOT EXISTS users_recovery ON users(recovery_hash)`,
  `CREATE TABLE IF NOT EXISTS tracks (id INTEGER PRIMARY KEY, vid TEXT UNIQUE NOT NULL, title TEXT, artist TEXT, dur INTEGER)`,
  `CREATE TABLE IF NOT EXISTS days (user_id INTEGER, day INTEGER, data BLOB NOT NULL, n INTEGER NOT NULL, PRIMARY KEY(user_id, day)) WITHOUT ROWID`,
  `CREATE TABLE IF NOT EXISTS months (user_id INTEGER, month INTEGER, minutes INTEGER, plays INTEGER, top TEXT, PRIMARY KEY(user_id, month)) WITHOUT ROWID`,
  `CREATE TABLE IF NOT EXISTS link_codes (code TEXT PRIMARY KEY, discord_id TEXT NOT NULL, name TEXT, exp INTEGER NOT NULL)`,
  `CREATE TABLE IF NOT EXISTS edit_links (hash TEXT PRIMARY KEY, user_id INTEGER NOT NULL, exp INTEGER NOT NULL)`,
];

/** Columns added after the first deploy: [table, column, definition]. Applied by /admin/migrate when missing. */
export const ADDED_COLUMNS: [string, string, string][] = [["users", "settings", "TEXT"], ["users", "avatar", "TEXT"], ["users", "tz", "TEXT"]];
