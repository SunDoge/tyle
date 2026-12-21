#include "query.h"
#include <limits.h>

// Transfer ownership only on success. Clean up partial SQLite objects here.
int32_t open_memory(sqlite3 **out) {
    sqlite3 *db = NULL;
    int code = sqlite3_open(":memory:", &db);
    if (code == SQLITE_OK)
        *out = db;
    else
        sqlite3_close_v2(db);
    return code;
}

static int prepare(sqlite3 *db, TyleStr sql, sqlite3_stmt **out) {
    if (sql.len > INT_MAX)
        return SQLITE_TOOBIG;
    int code = sqlite3_prepare_v2(db, (const char *)sql.data, (int)sql.len, out, NULL);
    if (code == SQLITE_OK && !*out)
        return SQLITE_ERROR;
    return code;
}

int32_t exec_one(sqlite3 *db, TyleStr sql) {
    sqlite3_stmt *stmt = NULL;
    int code = prepare(db, sql, &stmt);
    if (code != SQLITE_OK)
        return code;
    code = sqlite3_step(stmt);
    int result = sqlite3_finalize(stmt);
    return code == SQLITE_DONE ? result : code;
}

int32_t query_i64(sqlite3 *db, TyleStr sql, int64_t *out) {
    sqlite3_stmt *stmt = NULL;
    int code = prepare(db, sql, &stmt);
    if (code != SQLITE_OK)
        return code;
    code = sqlite3_step(stmt);
    if (code == SQLITE_ROW) {
        if (sqlite3_column_type(stmt, 0) == SQLITE_INTEGER)
            *out = sqlite3_column_int64(stmt, 0);
        else
            code = SQLITE_MISMATCH;
    }
    int result = sqlite3_finalize(stmt);
    return code == SQLITE_ROW ? result : code;
}
