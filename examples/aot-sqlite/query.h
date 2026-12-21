#ifndef TYLE_SQLITE_EXAMPLE_H
#define TYLE_SQLITE_EXAMPLE_H

#include <sqlite3.h>
#include "tyle_aot.h"

int32_t open_memory(sqlite3 **out);
int32_t exec_one(sqlite3 *db, TyleStr sql);
int32_t query_i64(sqlite3 *db, TyleStr sql, int64_t *out);

#endif
