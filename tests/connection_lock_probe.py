"""SQLite connection proxy for proving store statements hold the RLock."""


class LockedConnection:
    def __init__(self, connection, lock):
        self._real, self._store_lock, self.unlocked = connection, lock, []

    def execute(self, sql, *values):
        if not self._store_lock._is_owned():
            self.unlocked.append(sql)
        return self._real.execute(sql, *values)

    def executemany(self, sql, values):
        if not self._store_lock._is_owned():
            self.unlocked.append(sql)
        return self._real.executemany(sql, values)

    def __enter__(self):
        return self._real.__enter__()

    def __exit__(self, *error):
        return self._real.__exit__(*error)

    def __getattr__(self, name):
        return getattr(self._real, name)
