"""Single-row reads of the SQLite connection that all request threads share."""


def read_one(store, sql: str, values: tuple[object, ...] = ()):
    """Run and fetch as one step under the store lock.

    Without the lock another thread can use the connection between the two
    halves, and the caller gets a wrong row or an SQLite misuse error.
    """
    with store._lock:
        return store._connection.execute(sql, values).fetchone()
